//! Native buffer uploads pack disjoint writes into shared staging chunks,
//! one command encoder and one submission per contiguous write run (LLP 1177.010 W1, W10).
#![cfg(not(target_arch = "wasm32"))]

use exact_gpu_device::*;
use exact_gpu_wgpu::WgpuDevice;
use std::time::{Duration, Instant};

#[path = "fixtures/packed_upload.rs"]
mod fixtures;
use fixtures::*;
fn open_device(test_name: &str) -> Option<WgpuDevice> {
    match pollster::block_on(WgpuDevice::new(Capabilities::default())) {
        Ok(device) => Some(device),
        Err(error) => {
            eprintln!("NOT RUN: {test_name}: no hardware adapter: {error}");
            None
        }
    }
}

fn wait_replies(
    device: &mut WgpuDevice,
    want_readback: Option<(ReadbackId, u32)>,
) -> Option<Vec<u8>> {
    let deadline = Instant::now() + Duration::from_secs(30);
    let mut got_readback = None;
    loop {
        for reply in device.poll() {
            match reply.body {
                ReplyBody::Refused(r) => panic!("unexpected refusal: {r:?}"),
                ReplyBody::Fault { reason, .. } => panic!("unexpected device fault: {reason}"),
                ReplyBody::Readback {
                    id,
                    width,
                    height,
                    format,
                    bytes,
                } if want_readback.is_some_and(|(want_id, _)| id == want_id) => {
                    let want_h = want_readback.unwrap().1;
                    assert_eq!((width, height, format), (WIDTH, want_h, Format::Rgba8Unorm));
                    got_readback = Some(bytes);
                }
                _ => {}
            }
        }
        if want_readback.is_none() && !device.pending() {
            return None;
        }
        if got_readback.is_some() && !device.pending() {
            return got_readback;
        }
        assert!(Instant::now() < deadline, "GPU reply deadline");
        std::thread::sleep(Duration::from_millis(1));
    }
}

fn setup_readback(device: &mut WgpuDevice, records: u32) -> (Handle<Buffer>, Handle<Texture>, u32) {
    let g = device.generation();
    device.submit(SubmissionId(1), &setup(g, records));
    wait_replies(device, None);
    (
        Handle::new(0, g),
        Handle::new(0, g),
        readback_height(records),
    )
}

fn readback(
    device: &mut WgpuDevice,
    tex: Handle<Texture>,
    height: u32,
    sub: u64,
    id: ReadbackId,
) -> Vec<u8> {
    let frame = draw(device.generation(), tex, id);
    device.submit(SubmissionId(sub), &frame);
    wait_replies(device, Some((id, height))).expect("readback reply")
}

/// Submits every `WriteBuffer` of `frame` as its own single-command frame so
/// each range is sent unpacked through `Device`'s own interface.
fn submit_unpacked_per_frame(device: &mut WgpuDevice, frame: &Frame, start_sub: u64) -> u64 {
    let mut sub = start_sub;
    for (k, cmd) in frame.commands.iter().enumerate() {
        let Command::WriteBuffer {
            buffer,
            offset,
            bytes: range,
        } = *cmd
        else {
            panic!("expected WriteBuffer");
        };
        let slice = arena(frame, range).unwrap().to_vec();
        let single = Frame {
            commands: vec![Command::WriteBuffer {
                buffer,
                offset,
                bytes: ByteRange {
                    offset: 0,
                    length: slice.len() as u32,
                },
            }],
            bytes: slice,
        };
        device.submit(SubmissionId(sub), &single);
        sub += 1;
        // Periodically drain replies and completed staging chunks so 32,000
        // unpacked submissions stay within host memory.
        if (k + 1) % 64 == 0 {
            wait_replies(device, None);
        }
    }
    wait_replies(device, None);
    sub
}

#[test]
fn packed_disjoint_uploads_match_unpacked_bytes_and_later_overwrite_wins() {
    let Some(mut packed) =
        open_device("packed_disjoint_uploads_match_unpacked_bytes_and_later_overwrite_wins")
    else {
        return;
    };
    let Some(mut unpacked) =
        open_device("packed_disjoint_uploads_match_unpacked_bytes_and_later_overwrite_wins")
    else {
        return;
    };
    let (buf_p, tex_p, height_p) = setup_readback(&mut packed, RECORDS);
    let (buf_u, tex_u, height_u) = setup_readback(&mut unpacked, RECORDS);

    let init = base_bytes(RECORDS);
    let init_frame = |buf| Frame {
        commands: vec![Command::WriteBuffer {
            buffer: buf,
            offset: 0,
            bytes: ByteRange {
                offset: 0,
                length: init.len() as u32,
            },
        }],
        bytes: init.clone(),
    };
    packed.submit(SubmissionId(2), &init_frame(buf_p));
    wait_replies(&mut packed, None);
    unpacked.submit(SubmissionId(2), &init_frame(buf_u));
    wait_replies(&mut unpacked, None);

    let mut expected = init;
    // Include repeated writes to the same record (0, 100, 100 again, 63_998)
    // to prove later bytes in the same frame win.
    let overwrites = [0u32, 100, 100, 63_998];
    let frame_p = half_dirty_frame(buf_p, RECORDS, 2, &overwrites, &mut expected);
    let mut expected_u = base_bytes(RECORDS);
    let frame_u = half_dirty_frame(buf_u, RECORDS, 2, &overwrites, &mut expected_u);
    assert_eq!(expected, expected_u);

    packed.submit(SubmissionId(3), &frame_p);
    wait_replies(&mut packed, None);
    let next_u = submit_unpacked_per_frame(&mut unpacked, &frame_u, 3);

    let got_packed = readback(&mut packed, tex_p, height_p, 4, 1);
    let got_unpacked = readback(&mut unpacked, tex_u, height_u, next_u, 1);
    assert_eq!(got_packed.len(), BUF_BYTES);
    assert_eq!(
        got_packed, got_unpacked,
        "packed GPU bytes diverged from unpacked upload"
    );
    assert_eq!(
        got_packed, expected,
        "packed GPU bytes diverged from expected buffer contents"
    );

    // Also verify a packed frame whose disjoint writes exceed one 2 MiB staging chunk:
    // write all 64,000 records as 64,000 disjoint 40-byte commands (2,560,000 bytes).
    let mut big_cmds = Vec::with_capacity(RECORDS as usize);
    let mut big_bytes = Vec::with_capacity(BUF_BYTES);
    let mut rec = [0u8; RECORD_BYTES];
    for i in 0..RECORDS {
        fill_record(&mut rec, i, 9);
        let at = big_bytes.len() as u32;
        big_bytes.extend_from_slice(&rec);
        big_cmds.push(Command::WriteBuffer {
            buffer: buf_p,
            offset: i as u64 * RECORD_BYTES as u64,
            bytes: ByteRange {
                offset: at,
                length: RECORD_BYTES as u32,
            },
        });
        expected[i as usize * RECORD_BYTES..(i as usize + 1) * RECORD_BYTES].copy_from_slice(&rec);
    }
    packed.submit(
        SubmissionId(5),
        &Frame {
            commands: big_cmds,
            bytes: big_bytes,
        },
    );
    wait_replies(&mut packed, None);
    let got_big = readback(&mut packed, tex_p, height_p, 6, 2);
    assert_eq!(got_big, expected, "multi-chunk packed upload diverged");
}

#[cfg(debug_assertions)]
fn packed_cost_law(unpacked: bool, records: u32) -> Result<String, String> {
    let Some(mut device) = open_device("packed_cost_law") else {
        return Ok("NOT RUN".into());
    };
    let (buf, tex, height) = setup_readback(&mut device, records);
    device.seed_unpacked_upload(unpacked);

    let mut expected = vec![0u8; records as usize * RECORD_BYTES];
    let overwrites = [0u32, 100, 100, records - 2];
    let frame = half_dirty_frame(buf, records, 3, &overwrites, &mut expected);
    let dirty_bytes = frame.bytes.len() as u64;
    let max_chunks = dirty_bytes.div_ceil(2 * 1024 * 1024);

    let alloc_before = device.staging_allocations();
    let enc_before = device.upload_encoders();
    let sub_before = device.upload_submissions();
    let bytes_before = device.uploaded_bytes();

    device.submit(SubmissionId(2), &frame);
    wait_replies(&mut device, None);

    let allocs = device.staging_allocations() - alloc_before;
    let encoders = device.upload_encoders() - enc_before;
    let submissions = device.upload_submissions() - sub_before;
    let written = device.uploaded_bytes() - bytes_before;
    let got = readback(&mut device, tex, height, 3, 1);
    if got != expected {
        return Err(format!(
            "records={records}: GPU bytes diverged from expected"
        ));
    }
    let summary = format!(
        "records={records} ranges={} bytes={dirty_bytes} unpacked={unpacked}: staging={allocs} (bound {max_chunks}), encoders={encoders} (bound 1), submissions={submissions} (bound 1), written={written}",
        frame.commands.len()
    );
    eprintln!("PACKED_UPLOAD {summary}");
    if allocs > max_chunks {
        return Err(format!(
            "staging allocations {allocs} exceeded bound {max_chunks} ({summary})"
        ));
    }
    if encoders != 1 {
        return Err(format!(
            "upload encoders {encoders} exceeded bound 1 ({summary})"
        ));
    }
    if submissions != 1 {
        return Err(format!(
            "upload submissions {submissions} exceeded bound 1 ({summary})"
        ));
    }
    if written != dirty_bytes {
        return Err(format!(
            "uploaded bytes {written} did not match dirty bytes {dirty_bytes}"
        ));
    }
    Ok(summary)
}

#[cfg(debug_assertions)]
#[test]
fn packed_uploads_bound_staging_encoders_and_submissions() {
    for records in [8_000u32, RECORDS] {
        packed_cost_law(false, records).unwrap();
    }
}

#[cfg(debug_assertions)]
#[test]
fn seeded_unpacked_upload_is_refused() {
    if open_device("seeded_unpacked_upload_is_refused").is_none() {
        return;
    }
    for records in [8_000u32, RECORDS] {
        let err = packed_cost_law(true, records).unwrap_err();
        assert!(
            err.contains("exceeded bound"),
            "records={records}: expected seeded unpacked upload to exceed bound, got: {err}"
        );
    }
}

#[cfg(debug_assertions)]
const BELT_MAX_CHUNKS: usize = 4;
#[cfg(debug_assertions)]
const BELT_MAX_STAGED: usize = 4 * 1024 * 1024;
#[cfg(debug_assertions)]
const BELT_MAX_OPS: usize = 8_192;

#[cfg(debug_assertions)]
fn belt_retention_check(keep_all: bool) -> Result<(), String> {
    let Some(mut device) = open_device("belt_retention_check") else {
        return Ok(());
    };
    device.seed_keep_upload_belt(keep_all);
    let small_records = 8_000u32;
    let (small_buf, tex, height) = setup_readback(&mut device, small_records);
    let g = device.generation();
    let big_buf = Handle::new(1, g);
    let big_bytes: u64 = 256 * 1024 * 1024;
    let slice_len: usize = 16 * 1024;
    let ops_count = (big_bytes as usize) / slice_len; // 16,384 ops -> 256 MiB total

    let mut cmds = Vec::with_capacity(ops_count + 2);
    cmds.push(Command::CreateBuffer(
        big_buf,
        BufferDesc {
            size: big_bytes,
            usage: BufferUsage::COPY_DST,
        },
    ));
    for i in 0..ops_count {
        cmds.push(Command::WriteBuffer {
            buffer: big_buf,
            offset: (i * slice_len) as u64,
            bytes: ByteRange {
                offset: 0,
                length: slice_len as u32,
            },
        });
    }
    cmds.push(Command::Destroy(
        Kind::Buffer,
        Handle::new(big_buf.index, big_buf.generation),
    ));
    let big_frame = Frame {
        commands: cmds,
        bytes: vec![0x5a; slice_len],
    };
    device.submit(SubmissionId(2), &big_frame);

    // Ten small frames writing distinct records into small_buf; submit the first
    // immediately while the spike's maps may still be in flight, then drain each.
    let mut expected = vec![0u8; small_records as usize * RECORD_BYTES];
    let mut sub = 3u64;
    let mut steady_allocs = 0u64;
    for step in 0..10u32 {
        let mut rec = [0u8; RECORD_BYTES];
        let idx = step * 100;
        fill_record(&mut rec, idx, 50 + step);
        expected[idx as usize * RECORD_BYTES..(idx as usize + 1) * RECORD_BYTES]
            .copy_from_slice(&rec);
        let small = Frame {
            commands: vec![Command::WriteBuffer {
                buffer: small_buf,
                offset: idx as u64 * RECORD_BYTES as u64,
                bytes: ByteRange {
                    offset: 0,
                    length: RECORD_BYTES as u32,
                },
            }],
            bytes: rec.to_vec(),
        };
        let alloc_before = device.staging_allocations();
        device.submit(SubmissionId(sub), &small);
        sub += 1;
        wait_replies(&mut device, None);
        if step >= 1 {
            steady_allocs += device.staging_allocations() - alloc_before;
        }
    }

    let got = readback(&mut device, tex, height, sub, 9);
    if got != expected {
        return Err("small frames' GPU bytes diverged after 256 MiB spike".into());
    }
    let (chunks, staged_cap, ops_cap) = device.belt_retained();
    eprintln!(
        "BELT_RETENTION keep_all={keep_all} after 256 MiB + 10 small: chunks={chunks} (max {BELT_MAX_CHUNKS}), staged_cap={staged_cap} (max {BELT_MAX_STAGED}), ops_cap={ops_cap} (max {BELT_MAX_OPS}), steady_allocs={steady_allocs}"
    );
    if chunks > BELT_MAX_CHUNKS {
        return Err(format!(
            "retained chunks {chunks} exceeded ceiling {BELT_MAX_CHUNKS}"
        ));
    }
    if staged_cap > BELT_MAX_STAGED {
        return Err(format!(
            "retained staged capacity {staged_cap} exceeded ceiling {BELT_MAX_STAGED}"
        ));
    }
    if ops_cap > BELT_MAX_OPS {
        return Err(format!(
            "retained ops capacity {ops_cap} exceeded ceiling {BELT_MAX_OPS}"
        ));
    }
    if steady_allocs != 0 {
        return Err(format!(
            "steady small frames allocated {steady_allocs} new chunks"
        ));
    }
    Ok(())
}

#[cfg(debug_assertions)]
#[test]
fn upload_belt_drops_spike_memory_after_small_frames() {
    belt_retention_check(false).unwrap();
}

#[cfg(debug_assertions)]
#[test]
fn seeded_belt_keeping_everything_is_refused() {
    if open_device("seeded_belt_keeping_everything_is_refused").is_none() {
        return;
    }
    let err = belt_retention_check(true).unwrap_err();
    assert!(
        err.contains("exceeded ceiling"),
        "expected seeded belt keeping everything to exceed ceiling, got: {err}"
    );
}

fn median(mut values: Vec<Duration>) -> (Duration, Duration, Duration) {
    values.sort();
    (values[values.len() / 2], values[0], *values.last().unwrap())
}

#[test]
#[ignore = "timing benchmark; run in release with --ignored --nocapture"]
fn measure_half_dirty_frame_upload() {
    let Some(mut device) = open_device("measure_half_dirty_frame_upload") else {
        return;
    };
    let (buf, _tex, _height) = setup_readback(&mut device, RECORDS);
    let mut scratch = vec![0u8; BUF_BYTES];
    let frame = half_dirty_frame(buf, RECORDS, 7, &[], &mut scratch);

    // Warm up one frame so staging chunks are allocated before timing.
    device.submit(SubmissionId(2), &frame);
    wait_replies(&mut device, None);

    let t0 = Instant::now();
    device.submit(SubmissionId(3), &frame);
    wait_replies(&mut device, None);
    let elapsed = t0.elapsed();
    eprintln!(
        "UPLOAD_FRAME ranges={} bytes={}: elapsed={elapsed:?}",
        frame.commands.len(),
        frame.bytes.len()
    );
}

#[test]
#[ignore = "timing benchmark; run in release with --ignored --nocapture"]
fn measure_packed_vs_unpacked_half_dirty_upload() {
    let Some(mut device) = open_device("measure_packed_vs_unpacked_half_dirty_upload") else {
        return;
    };
    let (buf, _tex, _height) = setup_readback(&mut device, RECORDS);
    let mut scratch = vec![0u8; BUF_BYTES];
    let frame = half_dirty_frame(buf, RECORDS, 7, &[], &mut scratch);

    // Warm up one packed frame so staging belt is warm before timing.
    device.submit(SubmissionId(2), &frame);
    wait_replies(&mut device, None);

    let mut sub = 3u64;
    let mut packed_times = Vec::with_capacity(5);
    let mut unpacked_times = Vec::with_capacity(5);
    for run in 0..5 {
        let t0 = Instant::now();
        device.submit(SubmissionId(sub), &frame);
        wait_replies(&mut device, None);
        let tp = t0.elapsed();
        sub += 1;
        packed_times.push(tp);

        let t1 = Instant::now();
        sub = submit_unpacked_per_frame(&mut device, &frame, sub);
        let tu = t1.elapsed();
        unpacked_times.push(tu);

        eprintln!(
            "UPLOAD_BENCH run={}/5 ranges={} bytes={}: packed={:?} unpacked={:?} speedup={:.1}x",
            run + 1,
            frame.commands.len(),
            frame.bytes.len(),
            tp,
            tu,
            tu.as_secs_f64() / tp.as_secs_f64()
        );
    }
    let (pm, pmin, pmax) = median(packed_times);
    let (um, umin, umax) = median(unpacked_times);
    let ratio = um.as_secs_f64() / pm.as_secs_f64();
    eprintln!(
        "UPLOAD_BENCH SUMMARY: packed median={pm:?} ({pmin:?}..{pmax:?}), unpacked median={um:?} ({umin:?}..{umax:?}), speedup={ratio:.1}x (bar >= 3.0x)"
    );
    assert!(
        pm * 3 <= um,
        "packed median {pm:?} exceeded 1/3 of unpacked median {um:?}"
    );
}

#[cfg(debug_assertions)]
#[test]
fn completed_small_upload_reuses_the_chunk_for_a_larger_upload() {
    let mut device = pollster::block_on(WgpuDevice::new(Capabilities::default()))
        .expect("native adapter for the upload belt");
    let buffer = Handle::new(0, device.generation());
    device.submit(
        SubmissionId(1),
        &Frame {
            commands: vec![Command::CreateBuffer(
                buffer,
                BufferDesc {
                    size: 64 * 1024,
                    usage: BufferUsage::COPY_DST,
                },
            )],
            bytes: vec![],
        },
    );
    wait_replies(&mut device, None);
    let mut allocations = vec![device.staging_allocations()];
    for (submission, length) in [(2, 16 * 1024), (3, 64 * 1024)] {
        device.submit(
            SubmissionId(submission),
            &Frame {
                commands: vec![Command::WriteBuffer {
                    buffer,
                    offset: 0,
                    bytes: ByteRange { offset: 0, length },
                }],
                bytes: vec![0x5a; length as usize],
            },
        );
        wait_replies(&mut device, None);
        allocations.push(device.staging_allocations());
    }
    eprintln!("upload allocations (initial, after 16 KiB, after 64 KiB): {allocations:?}");
    assert_eq!(
        allocations,
        [0, 1, 1],
        "completed uploads share a belt chunk"
    );
}

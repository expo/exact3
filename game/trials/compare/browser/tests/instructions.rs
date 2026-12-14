//! The pinned compiler's arm64 Darwin development build bounds retired instructions
//! in a warmed advance. A per-slot path or a lost dense run exceeds the bound.
//! Release and the page have separate measurements.
#![cfg(debug_assertions)]
use exact_game_compare_browser::{Args, Drawn, Turning};
use exact_game_core::Settings;
use exact_game_core::Sim;
use exact_game_render_core::RenderFault;
use exact_game_web::{Renderer, WebGame};

// Darwin's rusage_info_v4 has a 16-byte UUID and 29 uint64_t fields before
// ri_instructions. Read the parent so interpreter startup is outside the count.
#[cfg(all(target_os = "macos", target_arch = "aarch64"))]
#[test]
fn arm64_darwin_development_advance_instruction_bound() {
    use std::io::{BufRead, BufReader, Write};
    use std::process::{Command, Stdio};

    // The counter covers the entire test process. Finish the write check first.
    warmed_advance_batches_pose_writes();
    let script = r#"
import ctypes, os, sys
usage = (ctypes.c_uint64 * 64)()
lib = ctypes.CDLL('/usr/lib/libSystem.B.dylib', use_errno=True)
for line in sys.stdin:
    if lib.proc_pid_rusage(os.getppid(), 4, ctypes.byref(usage)) != 0:
        raise OSError(ctypes.get_errno(), 'proc_pid_rusage')
    print(usage[31], flush=True)
"#;
    let mut probe = Command::new("python3")
        .args(["-c", script])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut request = probe.stdin.take().unwrap();
    let mut values = BufReader::new(probe.stdout.take().unwrap()).lines();
    let mut instructions = || -> u64 {
        writeln!(request).unwrap();
        values
            .next()
            .expect("the native counter must answer")
            .unwrap()
            .parse()
            .unwrap()
    };
    for n in [512, 4096] {
        let (mut sim, mut renderer, settings) = warmed(n);
        for sparse in [false, true] {
            if sparse {
                renderer.inject(RenderFault::PoseRunSlotBySlot);
            }
            let start = instructions();
            for _ in 0..48 {
                renderer.advance(&mut sim, &mut [], 1, &settings);
            }
            let work = instructions() - start;
            let bound = 48 * (55_000 + 108 * u64::from(n));
            eprintln!("N={n} sparse={sparse}: {work} instructions, bound {bound}");
            assert_eq!(work <= bound, !sparse);
        }
    }
    drop(request);
    assert!(probe.wait().unwrap().success());
}

fn warmed(n: u32) -> (Sim, Renderer, Settings) {
    let args = Args {
        n,
        turning: Turning::All,
        sprites: true,
    };
    let mut sim = Sim::new::<Drawn>(args, 7, Drawn::identity()).unwrap();
    let mut renderer = Renderer::new(Default::default(), 1, 1);
    Drawn::producers(&mut renderer);
    let settings = Settings::default();
    renderer.advance(&mut sim, &mut [], 3, &settings);
    (sim, renderer, settings)
}

/// Count pose batches even on hosts without Darwin's instruction counter.
#[cfg_attr(not(all(target_os = "macos", target_arch = "aarch64")), test)]
fn warmed_advance_batches_pose_writes() {
    for n in [512, 4096] {
        let (mut sim, mut renderer, settings) = warmed(n);
        for sparse in [false, true] {
            if sparse {
                renderer.inject(RenderFault::PoseRunSlotBySlot);
            }
            let before = renderer.counters();
            renderer.advance(&mut sim, &mut [], 1, &settings);
            let after = renderer.counters();
            // The orbiting camera moves along with the n sprites.
            let poses = u64::from(n) + 1;
            let writes = after.pose_mirror_writes - before.pose_mirror_writes;
            eprintln!("N={n} sparse={sparse}: {poses} moving poses in {writes} writes");
            assert_eq!(after.logical_pose_writes, before.logical_pose_writes);
            if sparse {
                assert_eq!(writes, poses);
            } else {
                assert!((1..=poses.div_ceil(512)).contains(&writes));
            }
        }
    }
}

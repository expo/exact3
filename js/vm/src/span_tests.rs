//! The span loop completes a bitwise operator on two numbers where the
//! general path roots both operands first. At a heap boundary the two must
//! answer, fail, collect and spend alike, under every schedule.
use super::*;
use exact_js_vm_api::bytecode::{BytecodeArtifact, Function, Op};

struct Door;
impl Host for Door {
    fn post(&mut self, _: RequestId, _: u32, _: Vec<HostArg>) {
        panic!("unexpected effect")
    }
    fn call_sync(&mut self, _: u32, _: Vec<HostArg>) -> Result<HostValue, String> {
        panic!("unexpected host call")
    }
}

/// `return a | b` on 5 and 3 under `schedule`, with the heap limit (or the
/// collection threshold) `room` bytes above the charge before the call: the
/// answer, the fuel, the charge after and the collections run.
fn bitwise_at(
    schedule: u32,
    general: bool,
    room: usize,
    threshold: bool,
) -> (Result<V, String>, u64, usize, u64) {
    let mut f = Function::new("run", 4);
    f.emit(Op::BitOr, &[3, 0, 1]);
    f.emit(Op::Return, &[3]);
    let mut bytes = BytecodeArtifact::new(vec![f]).encode();
    bytes[8..12].copy_from_slice(&schedule.to_le_bytes());
    let program = verify::verify_checkpoint_bytecode(&bytes, verify::LINKED).unwrap();
    let mut r = Realm::new(Limits::default(), SessionInputs::default());
    r.state.program = Some(program);
    r.state.sync_tables_charge();
    if general {
        r.seed(counts::Seed::GeneralDispatch);
    }
    let base = r.charged();
    if threshold {
        r.state.threshold = (base + room) as u64;
    } else {
        r.state.limits.heap_bytes = base + room;
    }
    r.remaining = 1 << 20;
    let fuel = r.state.fuel;
    let result = r
        .run(0, V::UNDEFINED, &[V::int(5), V::int(3)], &mut Door)
        .map_err(|e| format!("{e:?}"));
    (
        result,
        r.state.fuel - fuel,
        r.charged(),
        r.state.counts.collections.get(),
    )
}

/// For every heap limit and every collection threshold within 256 bytes of
/// the call's charge, the span and the general path give the same answer or
/// failure, spend the same fuel, leave the same charge and collect alike.
#[test]
fn seeded_a_bitwise_operator_at_the_heap_boundary_is_the_general_paths() {
    let mut differences = vec![];
    for schedule in [6, 7] {
        for threshold in [false, true] {
            for room in (0..=256).step_by(4) {
                let span = bitwise_at(schedule, false, room, threshold);
                let general = bitwise_at(schedule, true, room, threshold);
                if span != general {
                    differences.push(format!(
                        "schedule {schedule}, {} {room} bytes above: span {span:?}, general {general:?}",
                        if threshold { "threshold" } else { "limit" }
                    ));
                }
            }
        }
    }
    assert!(differences.is_empty(), "{}", differences.join("\n"));
}

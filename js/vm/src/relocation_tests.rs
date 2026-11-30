//! An older checkpoint's scratch globals in slots 2 to 4 move to slots of
//! their own at restore. Every instruction form with a global operand, taken
//! from the opcode table, and every optimisation that captures one, answers
//! with the same values and fuel as the same program written today against
//! those slots, and the restored image encodes back to the bytes it was
//! read from.
use super::*;
use exact_js_vm_api::bytecode::{BytecodeArtifact, Constant, Function, Op, Operand};

struct NoHost;
impl Host for NoHost {
    fn post(&mut self, _: RequestId, _: u32, _: Vec<HostArg>) {
        panic!("unexpected host request");
    }
    fn call_sync(&mut self, _: u32, _: Vec<HostArg>) -> Result<HostValue, String> {
        panic!("unexpected synchronous host request");
    }
}

/// Emits the counted byte loop `Reduction::lower` recognises, with its
/// binding checks against sentinel slot `s` and class slot `c`.
fn counted_loop(f: &mut Function, s: u32, c: u32) {
    use Op::*;
    let (index, end, sum, view) = (1, 2, 3, 4);
    let t = |n: u32| 5 + n;
    let head = f.emit(Move, &[t(0), index]);
    f.emit(CheckBinding, &[t(0), s, c]);
    f.emit(Move, &[t(1), end]);
    f.emit(CheckBinding, &[t(1), s, c]);
    f.emit(Lt, &[t(2), t(0), t(1)]);
    let exit = f.emit_wide(JumpIfFalse, &[t(2), 0]);
    f.emit(Move, &[t(3), sum]);
    f.emit(CheckBinding, &[t(3), s, c]);
    f.emit(Move, &[t(4), view]);
    f.emit(CheckBinding, &[t(4), s, c]);
    f.emit(Move, &[t(5), index]);
    f.emit(CheckBinding, &[t(5), s, c]);
    f.emit(GetElem, &[t(6), t(4), t(5)]);
    f.emit(Add, &[t(7), t(3), t(6)]);
    f.emit(Move, &[t(8), sum]);
    f.emit(CheckBinding, &[t(8), s, c]);
    f.emit(Move, &[sum, t(7)]);
    f.emit(Move, &[t(9), index]);
    f.emit(CheckBinding, &[t(9), s, c]);
    f.emit(ToNumeric, &[t(10), t(9)]);
    f.emit(LoadInt, &[t(11), 1]);
    f.emit(Increment, &[t(12), t(10), t(11)]);
    f.emit(Move, &[t(13), index]);
    f.emit(CheckBinding, &[t(13), s, c]);
    f.emit(Move, &[index, t(12)]);
    f.emit(CheckFuel, &[]);
    f.emit(Jump, &[head]);
    let after = f.code.len() as u32;
    let at = exit as usize + 2 + 4;
    f.code[at..at + 4].copy_from_slice(&after.to_le_bytes());
}

/// The probes of one form, with slot `g(n)` standing for scratch slot `n`.
/// `setup` stores a sentinel object in slot 2, an error class in slot 3 and
/// the number 4 in slot 4.
fn program(form: &str, g: impl Fn(u32) -> u32, globals: u32) -> (Vec<u8>, Vec<&'static str>) {
    use Op::*;
    let mut setup = Function::new("setup", 4);
    setup.emit(NewObject, &[0, 0]);
    setup.emit(StoreGlobal, &[g(2), 0]);
    setup.emit(ErrorConstructor, &[1, 0]);
    setup.emit(LoadNull, &[2]);
    setup.emit(NewClass, &[3, 1, 2]);
    setup.emit(StoreGlobal, &[g(3), 3]);
    setup.emit(LoadInt, &[0, 4]);
    setup.emit(StoreGlobal, &[g(4), 0]);
    setup.emit(Return, &[0]);
    let mut functions = vec![setup];
    let probes = match form {
        "LoadGlobal" | "StoreGlobal" => {
            let mut read = Function::new("read", 2);
            read.emit(LoadGlobal, &[0, g(4)]);
            read.emit(LoadInt, &[1, 3]);
            read.emit(Add, &[0, 0, 1]);
            read.emit(StoreGlobal, &[g(4), 0]);
            read.emit(LoadGlobal, &[0, g(4)]);
            read.emit(Return, &[0]);
            functions.push(read);
            vec!["read", "read"]
        }
        "CheckBinding" => {
            let mut hit = Function::new("hit", 1);
            hit.emit(LoadGlobal, &[0, g(2)]);
            hit.emit(CheckBinding, &[0, g(2), g(3)]);
            hit.emit(Return, &[0]);
            let mut miss = Function::new("miss", 1);
            miss.emit(LoadInt, &[0, 1]);
            miss.emit(CheckBinding, &[0, g(2), g(3)]);
            miss.emit(Return, &[0]);
            functions.extend([hit, miss]);
            vec!["hit", "miss"]
        }
        "reduction" => {
            // The loop's view becomes the sentinel, so the binding check on
            // the view throws before the first element is read.
            let mut sum = Function::new("sum", 19);
            sum.emit(NewArray, &[4]);
            sum.emit(LoadInt, &[3, 7]);
            sum.emit(ArrayPush, &[4, 3]);
            sum.emit(ArrayPush, &[4, 3]);
            sum.emit(StoreGlobal, &[g(2), 4]);
            sum.emit(LoadInt, &[1, 0]);
            sum.emit(LoadInt, &[2, 2]);
            sum.emit(LoadInt, &[3, 0]);
            counted_loop(&mut sum, g(2), g(3));
            sum.emit(Return, &[3]);
            let mut clean = Function::new("clean", 19);
            clean.emit(NewArray, &[4]);
            clean.emit(LoadInt, &[3, 7]);
            clean.emit(ArrayPush, &[4, 3]);
            clean.emit(ArrayPush, &[4, 3]);
            clean.emit(LoadInt, &[1, 0]);
            clean.emit(LoadInt, &[2, 2]);
            clean.emit(LoadInt, &[3, 0]);
            counted_loop(&mut clean, g(2), g(3));
            clean.emit(Return, &[3]);
            functions.extend([sum, clean]);
            vec!["sum", "clean"]
        }
        other => panic!("no relocation case for {other}"),
    };
    let mut artifact = BytecodeArtifact::new(functions);
    artifact.constants = vec![Constant::String(b"ReferenceError".to_vec())];
    artifact.globals = globals;
    (artifact.encode(), probes)
}

fn run(realm: &mut Realm, probes: &[&str]) -> Vec<(String, u64)> {
    probes
        .iter()
        .map(|export| {
            let fuel = realm.fuel_spent();
            let outcome = match realm.start_call(export, &[], &[], &Shape::Number, &mut NoHost) {
                CallOutcome::Settled(Err(Failure::Thrown(thrown))) => {
                    if let Some(handle) = &thrown.handle {
                        realm.release_thrown(handle).unwrap();
                    }
                    format!("thrown {}", thrown.text)
                }
                other => format!("{other:?}"),
            };
            (outcome, realm.fuel_spent() - fuel)
        })
        .collect()
}

/// Every form with a global operand, read from the opcode table.
fn forms() -> Vec<&'static str> {
    let mut forms: Vec<_> = Op::ALL
        .iter()
        .filter(|op| op.operands().contains(&Operand::Global))
        .map(|op| match op {
            Op::LoadGlobal => "LoadGlobal",
            Op::StoreGlobal => "StoreGlobal",
            Op::CheckBinding => "CheckBinding",
            other => panic!("no relocation case for {other:?}"),
        })
        .collect();
    // The counted-loop reduction captures CheckBinding's sentinel slot.
    forms.push("reduction");
    forms
}

#[test]
fn seeded_every_global_operand_of_an_older_checkpoint_is_relocated() {
    let mut compared = 0;
    for form in forms() {
        for count in [5, 9] {
            let (legacy, probes) = program(form, |n| n, count);
            assert!(Realm::verify_bytecode(&legacy).is_err(), "{form}");
            let verified = verify::verify_checkpoint_bytecode(&legacy, verify::LINKED).unwrap();
            for body in &verified.0.functions {
                for (pc, cell) in body.code.iter().enumerate() {
                    let inst = body.unpack(cell.word);
                    for (i, kind) in inst.op.operands().iter().enumerate() {
                        assert!(
                            *kind != Operand::Global || !(2..=4).contains(&inst.args[i]),
                            "{form} {count}: {:?} at {pc} keeps slot {}",
                            inst.op,
                            inst.args[i]
                        );
                    }
                }
                for reduction in &body.reductions {
                    assert!(!(2..=4).contains(&reduction.sentinel), "{form} {count}");
                }
            }
            if form == "reduction" {
                assert_eq!(
                    verified.0.functions[1..]
                        .iter()
                        .map(|b| b.reductions.len())
                        .sum::<usize>(),
                    2,
                    "both loops reduce"
                );
            }
            let mut live = Realm::new(Limits::default(), Default::default());
            live.load(verified).unwrap();
            let set = run(&mut live, &["setup"]);
            let image = Realm::encode_snapshot(&live.snapshot().unwrap());
            let mut restored = Realm::from_checkpoint(&image, Limits::default()).unwrap();
            assert_eq!(
                Realm::encode_snapshot(&restored.snapshot().unwrap()).bytes,
                image.bytes,
                "{form} {count}: restored image"
            );
            let kept = run(&mut live, &probes);
            let resumed = run(&mut restored, &probes);
            assert_eq!(resumed, kept, "{form} {count}: restored and live");
            assert_eq!(
                Realm::encode_snapshot(&restored.snapshot().unwrap()).bytes,
                Realm::encode_snapshot(&live.snapshot().unwrap()).bytes,
                "{form} {count}: images after the probes"
            );
            assert_eq!(restored.state.globals[2..5], [V::UNDEFINED; 3]);

            let start = count.max(5);
            let (today, _) = program(form, |n| start + n - 2, start + 3);
            let mut current = Realm::new(Limits::default(), Default::default());
            current
                .load(Realm::verify_bytecode(&today).unwrap())
                .unwrap();
            assert_eq!(run(&mut current, &["setup"]), set, "{form} {count}");
            assert_eq!(
                run(&mut current, &probes),
                resumed,
                "{form} {count}: today's program"
            );
            if form == "CheckBinding" || form == "reduction" {
                assert!(resumed[0].0.starts_with("thrown"), "{form}: {resumed:?}");
            }
            compared += 1;
        }
    }
    assert_eq!(compared, 8);
}

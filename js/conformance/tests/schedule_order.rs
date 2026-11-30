//! Fuel schedule 10 against fuel schedule 11 (LLP 1189): each generated
//! program of `support/schedule_forms.rs` answers alike as each compiles it,
//! its getters, iterator methods and proxy traps called in the same order
//! and its error stacks as deep; and a program of schedule 10 holds no
//! instruction of schedule 11.
#[path = "support/schedule_forms.rs"]
mod schedule_forms;
use exact_js_vm::Realm;
use exact_js_vm_api::bytecode::{BytecodeArtifact, Function, Op, Operand};
use exact_js_vm_api::JsRealm;
use schedule_forms::{answers, compiled, programs};

#[test]
fn both_schedules_answer_alike_with_their_effects_in_one_order() {
    let programs = programs();
    let mut findings = Vec::new();
    for source in &programs {
        let (earlier, newest) = (
            answers(&compiled(source, 10)),
            answers(&compiled(source, 11)),
        );
        let current = answers(&compiled(source, 12));
        if earlier != newest || current != newest {
            findings.push(format!(
                "schedule 10 {earlier:?}\nschedule 11 {newest:?}\nschedule 12 {current:?}\n{source}"
            ));
        }
    }
    assert!(
        findings.is_empty(),
        "{} of {} programs:\n{}",
        findings.len(),
        programs.len(),
        findings.join("\n---\n")
    );
}

/// A function holding `op` alone, with operands the verifier would accept
/// under the schedule that dates it.
fn holding(op: Op) -> Vec<u8> {
    let mut function = Function::new("main", 8);
    let args: Vec<u32> = op
        .operands()
        .iter()
        .map(|kind| match kind {
            Operand::Count => 1,
            _ => 0,
        })
        .collect();
    function.emit(op, &args);
    function.emit(Op::Return, &[0]);
    let mut artifact = BytecodeArtifact::new(vec![function.clone(), function]);
    artifact.functions[1].name = String::new();
    artifact.encode()
}

#[test]
fn a_schedule_10_program_holds_no_instruction_of_schedule_11() {
    let mut dated = 0;
    for &op in Op::ALL.iter().filter(|op| op.since() == 11) {
        let mut bytes = holding(op);
        for schedule in 7..=10u32 {
            bytes[8..12].copy_from_slice(&schedule.to_le_bytes());
            let refusal = Realm::verify_bytecode(&bytes).err().map(|e| e.message);
            assert_eq!(
                refusal.as_deref(),
                Some("instruction is newer than the fuel schedule"),
                "schedule {schedule} and {op:?}"
            );
        }
        dated += 1;
    }
    assert!(dated >= 14, "{dated} instructions dated to schedule 11");
}

use super::*;
use crate::{evaluate, Evaluation, Held, Reads, Value, Verdict};
use core::convert::Infallible;

struct Empty;

impl<'a> Reads<'a> for Empty {
    type Row = ();
    type Error = Infallible;

    fn key(&self, _: u16, _: &[Value<'a>]) -> Result<Held<Option<()>>, Infallible> {
        unreachable!()
    }

    fn field(&self, (): (), _: u32) -> Option<Value<'a>> {
        unreachable!()
    }
}

#[test]
fn seeded_invalid_state_is_a_fault() {
    let bytes = Builder::new(&[], 0).finish().unwrap();
    let mut form = Form::decode(&bytes).unwrap();
    form.code[0] = Instruction::Param(0);
    form.count = 1;

    let mut out = Evaluation::new();
    assert_eq!(evaluate(&form, &[], &Empty, &mut out), Ok(Verdict::Fault));
    assert_eq!(out.verdict(), Some(Verdict::Fault));
    assert_eq!((out.reads().count(), out.changes().count()), (0, 0));
}

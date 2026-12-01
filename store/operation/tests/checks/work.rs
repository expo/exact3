use super::*;
use crate::form::{Builder, Fields};
use core::cell::Cell;
use core::convert::Infallible;
use Instruction::*;

struct Counted {
    key_calls: Cell<usize>,
    field_calls: Cell<usize>,
}

impl<'a> Reads<'a> for Counted {
    type Row = i64;
    type Error = Infallible;

    fn key(&self, _: u16, key: &[Value<'a>]) -> Result<Held<Option<i64>>, Infallible> {
        self.key_calls.set(self.key_calls.get() + 1);
        let [Value::Int(index)] = key else {
            panic!("expected numeric key")
        };
        Ok(Held::Yes(Some(*index)))
    }

    fn field(&self, _: i64, _: u32) -> Option<Value<'a>> {
        self.field_calls.set(self.field_calls.get() + 1);
        Some(Value::Int(0))
    }
}

fn work_bound(size: usize, excess: bool) -> bool {
    let mut code = Vec::new();
    for row in 0..size {
        code.extend([
            Int(row as i64),
            Key {
                collection: 0,
                arity: 1,
                slot: row as u8,
                absent: 0,
            },
        ]);
    }
    for row in 0..size {
        code.extend([
            Int(1),
            Set {
                collection: 0,
                slot: row as u8,
                fields: Fields::new(&[2]),
            },
        ]);
    }
    let mut builder = Builder::new(&[], 1);
    for instruction in code {
        builder.push(instruction).unwrap();
    }
    let bytes = builder.finish().unwrap();
    let form = Form::decode(&bytes).unwrap();
    let reads = Counted {
        key_calls: Cell::new(0),
        field_calls: Cell::new(0),
    };
    let mut out = Evaluation::new();
    if excess {
        assert_eq!(evaluate(&form, &[], &reads, &mut out), Ok(Verdict::Changed));
    }
    assert_eq!(evaluate(&form, &[], &reads, &mut out), Ok(Verdict::Changed));
    assert_eq!(out.reads().count(), size);
    assert_eq!(out.changes().count(), size);
    out.steps == 4 * size && reads.key_calls.get() == size && reads.field_calls.get() == size
}

#[test]
fn seeded_extra_snapshot_work_breaks_the_bound() {
    for size in [1, 8] {
        assert!(work_bound(size, false));
        assert!(!work_bound(size, true));
    }
}

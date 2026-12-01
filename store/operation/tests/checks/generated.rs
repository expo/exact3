use super::*;
use exact_operation::form::{Checked, MAX_KEY_ARITY, MAX_PARAMS};
use Instruction::*;

struct Rows(u64);

impl<'a> Reads<'a> for Rows {
    type Row = u64;
    type Error = Infallible;

    fn key(&self, collection: u16, terms: &[Value<'a>]) -> Result<Held<Option<u64>>, Infallible> {
        let mut random = Number(self.0 ^ u64::from(collection));
        for value in terms {
            let word = match value {
                Value::Text(text) => text
                    .bytes()
                    .fold(0_u64, |word, b| word.rotate_left(7) ^ u64::from(b)),
                Value::Int(value) => *value as u64,
                Value::Bool(value) => u64::from(*value),
            };
            random.0 = random.next() ^ word;
        }
        Ok(match random.pick(16) {
            0 => Held::NotHeld,
            1 => Held::Yes(None),
            _ => Held::Yes(Some(random.next())),
        })
    }

    fn field(&self, row: u64, field: u32) -> Option<Value<'a>> {
        let mut random = Number(row ^ u64::from(field));
        match random.pick(4) {
            0 => Some(Value::Text("stored")),
            1 => Some(Value::Int(random.next() as i64)),
            2 => Some(Value::Bool(random.pick(2) != 0)),
            _ => None,
        }
    }
}

fn ty(random: &mut Number) -> Type {
    [Type::Text, Type::Int, Type::Bool][random.pick(3)]
}

fn value(ty: Type, random: &mut Number) -> Value<'static> {
    match ty {
        Type::Text => Value::Text(["", "a", "é界𐐷", "stored"][random.pick(4)]),
        Type::Int => Value::Int([0, i64::MIN, i64::MAX, random.next() as i64][random.pick(4)]),
        Type::Bool => Value::Bool(random.pick(2) != 0),
    }
}

fn literal(value: Value<'_>) -> Instruction<'_> {
    match value {
        Value::Text(text) => Text(text),
        Value::Int(int) => Int(int),
        Value::Bool(bool) => Bool(bool),
    }
}

fn code<'a>(random: &mut Number, fields: &'a [u32], params: &[Type]) -> Vec<Instruction<'a>> {
    let mut code = Vec::new();
    let comparisons = [
        exact_operation::form::Compare::Eq,
        exact_operation::form::Compare::Ne,
        exact_operation::form::Compare::Lt,
        exact_operation::form::Compare::Le,
        exact_operation::form::Compare::Gt,
        exact_operation::form::Compare::Ge,
    ];
    let choices = [Type::Text, Type::Int, Type::Bool];
    let collection = random.next() as u16;
    let slot = 0;
    let arity = 1 + random.pick(MAX_KEY_ARITY);
    for term in 0..arity {
        code.push(if term < params.len() {
            Param(term as u8)
        } else {
            literal(value(ty(random), random))
        });
    }
    code.push(key(collection, arity as u8, slot, 1));
    let compare = comparisons[random.pick(comparisons.len())];
    let operand = match compare {
        exact_operation::form::Compare::Eq | exact_operation::form::Compare::Ne => {
            choices[random.pick(choices.len())]
        }
        _ => Type::Int,
    };
    if random.pick(2) == 0 {
        code.push(field(slot, random.next() as u32, operand));
    } else if operand == Type::Int && random.pick(2) == 0 {
        code.extend([Text("é界𐐷"), Bytes]);
    } else {
        code.push(literal(value(operand, random)));
    }
    code.push(literal(value(operand, random)));
    code.extend([Compare(compare), Bool(random.pick(2) != 0)]);
    code.push(if random.pick(2) == 0 { And } else { Or });
    if random.pick(2) == 0 {
        code.push(Not);
    }
    code.push(Require { code: 0 });
    for _ in fields {
        code.push(literal(value(ty(random), random)));
    }
    code.push(Set {
        collection,
        slot,
        fields: Fields::new(fields),
    });
    code
}

fn check_bytes<'a>(bytes: &'a [u8], random: &mut Number, start: u64) -> Option<Form<'a>> {
    let form = match without_alloc(|| Form::decode(bytes)) {
        Ok(form) => form,
        Err(error) => {
            assert_eq!(Checked::new(bytes.to_vec()).unwrap_err(), error);
            return None;
        }
    };
    let params: Vec<_> = form.params().collect();
    let mut builder = exact_operation::form::Builder::new(&params, form.codes());
    for instruction in form.instructions() {
        builder.push(instruction).unwrap();
    }
    assert_eq!(builder.finish().unwrap(), bytes, "starting number {start}");
    let mut args = [Value::Bool(false); MAX_PARAMS];
    let mut count = 0;
    for param in form.params() {
        args[count] = value(param, random);
        count += 1;
    }
    let mut out = Evaluation::new();
    let rows = Rows(random.next());
    let verdict = without_alloc(|| evaluate(&form, &args[..count], &rows, &mut out)).unwrap();
    assert!(
        !matches!(verdict, Verdict::Fault | Verdict::Arguments),
        "starting number {start}"
    );
    assert_eq!(out.verdict(), Some(verdict));
    let checked = Checked::new(bytes.to_vec()).unwrap();
    let cached = without_alloc(|| checked.form());
    assert!(
        cached.instructions().eq(form.instructions()),
        "checked instructions, starting number {start}"
    );
    assert!(cached.params().eq(form.params()), "starting number {start}");
    assert_eq!(cached.codes(), form.codes(), "starting number {start}");
    let mut again = Evaluation::new();
    let cached_verdict =
        without_alloc(|| evaluate(&cached, &args[..count], &rows, &mut again)).unwrap();
    assert_eq!(cached_verdict, verdict, "starting number {start}");
    assert!(
        out.reads()
            .map(|read| (read.collection, read.key, read.found))
            .eq(again
                .reads()
                .map(|read| (read.collection, read.key, read.found))),
        "checked reads, starting number {start}"
    );
    let mut checked_changes = again.changes();
    for change in out.changes() {
        let saved = checked_changes.next().unwrap();
        assert_eq!(
            (saved.collection, saved.key, saved.row),
            (change.collection, change.key, change.row),
            "starting number {start}"
        );
        assert!(
            saved.fields().eq(change.fields()),
            "starting number {start}"
        );
    }
    assert!(checked_changes.next().is_none(), "starting number {start}");
    Some(form)
}

#[test]
fn seeded_generated_bytes_round_trip_and_decode_safely_without_allocating() {
    let mut damaged_accepted = 0;
    for start in 0..100_000 {
        let mut random = Number(start);
        let params: Vec<_> = (0..random.pick(MAX_PARAMS + 1))
            .map(|_| ty(&mut random))
            .collect();
        let mut fields: Vec<_> = (0..=random.pick(4))
            .map(|i| (random.next() as u32 & !7) | i as u32)
            .collect();
        fields.sort_unstable();
        let instructions = code(&mut random, &fields, &params);
        let bytes = build(&params, 2, &instructions);
        let form = check_bytes(&bytes, &mut random, start)
            .unwrap_or_else(|| panic!("starting number {start}: generated form was refused"));
        assert!(
            form.params().eq(params.iter().copied()),
            "starting number {start}"
        );
        assert_eq!(form.codes(), 2, "starting number {start}");
        assert!(
            form.instructions().eq(instructions),
            "starting number {start}"
        );
        let mut damaged = bytes.clone();
        let index = random.pick(damaged.len());
        let byte = damaged[index];
        damaged[index] ^= 1 << random.pick(8);
        damaged_accepted += usize::from(check_bytes(&damaged, &mut random, start).is_some());
        damaged[index] = byte;
        damaged.remove(index);
        damaged_accepted += usize::from(check_bytes(&damaged, &mut random, start).is_some());
        damaged.insert(index, byte);
        damaged.insert(index, random.next() as u8);
        damaged_accepted += usize::from(check_bytes(&damaged, &mut random, start).is_some());

        let mut arbitrary = vec![0; random.pick(128)];
        for chunk in arbitrary.chunks_mut(8) {
            chunk.copy_from_slice(&random.next().to_le_bytes()[..chunk.len()]);
        }
        check_bytes(&arbitrary, &mut random, start);
        if arbitrary.len() >= 12 {
            arbitrary[..12].copy_from_slice(&bytes[..12]);
            check_bytes(&arbitrary, &mut random, start);
        }
    }
    assert!(damaged_accepted > 0);
}

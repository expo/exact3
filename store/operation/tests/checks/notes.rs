use super::*;
use Instruction::*;

struct Note<'a> {
    title: &'a str,
    body: &'a str,
}

struct Notes<'a>(Note<'a>);

impl<'a> Reads<'a> for Notes<'a> {
    type Row = ();
    type Error = Infallible;

    fn key(&self, collection: u16, terms: &[Value<'a>]) -> Result<Held<Option<()>>, Infallible> {
        assert_eq!(collection, 0);
        Ok(Held::Yes((terms == [Value::Text("note")]).then_some(())))
    }

    fn field(&self, (): (), field: u32) -> Option<Value<'a>> {
        assert_eq!(field, 2);
        Some(Value::Text(self.0.title))
    }
}

fn notes_form() -> Vec<u8> {
    build(
        &[Type::Text, Type::Text],
        2,
        &[
            Param(1),
            Bytes,
            Int(64),
            Compare(exact_operation::form::Compare::Le),
            Require { code: 0 },
            Param(0),
            key(0, 1, 0, 1),
            Param(1),
            set(0, &[2]),
        ],
    )
}

fn replace<'a>(row: &mut Note<'a>, note: &str, title: &'a str) -> Verdict {
    if title.len() > 64 {
        Verdict::Refused(0)
    } else if note != "note" {
        Verdict::Refused(1)
    } else if title == row.title {
        Verdict::Unchanged
    } else {
        row.title = title;
        Verdict::Changed
    }
}

#[test]
fn seeded_notes_replace_matches_the_utf8_rule() {
    let bytes = notes_form();
    let form = without_alloc(|| Form::decode(&bytes)).unwrap();
    let mut random = Number(0x64);
    let mut verdicts = [0; 4];
    for case in 0..2048 {
        let ch = ["a", "é", "界", "𐐷"][random.pick(4)];
        let length = 61 + random.pick(8);
        let mut title = ch.repeat(length / ch.len());
        title.push_str(&" ".repeat(length % ch.len()));
        let other_title = format!("previous {case}");
        let body = format!("body {case}");
        let previous = if random.pick(3) == 0 {
            title.as_str()
        } else {
            other_title.as_str()
        };
        let note = if random.pick(4) == 0 {
            "missing"
        } else {
            "note"
        };
        let snapshot = Notes(Note {
            title: previous,
            body: &body,
        });
        let mut expected = Note {
            title: previous,
            body: &body,
        };
        let verdict = replace(&mut expected, note, &title);

        let mut out = Evaluation::new();
        let actual = without_alloc(|| {
            evaluate(
                &form,
                &[Value::Text(note), Value::Text(&title)],
                &snapshot,
                &mut out,
            )
            .unwrap()
        });
        assert_eq!(actual, verdict, "case {case}, title has {length} bytes");
        assert_eq!(out.verdict(), Some(verdict));
        match actual {
            Verdict::Refused(0) => {
                verdicts[0] += 1;
                assert_eq!(out.reads().count(), 0, "title guard reads no row");
            }
            _ => {
                let read = out.reads().next().unwrap();
                assert_eq!((read.collection, read.key), (0, &[Value::Text(note)][..]));
                assert_eq!(read.found, Held::Yes((note == "note").then_some(())));
                assert_eq!(out.reads().count(), 1);
            }
        }

        let mut actual = Note {
            title: previous,
            body: snapshot.0.body,
        };
        if let Some(change) = out.changes().next() {
            assert_eq!(out.changes().count(), 1);
            assert_eq!(
                (change.collection, change.key, change.row),
                (0, &[Value::Text(note)][..], ())
            );
            let [(2, Value::Text(value))] = &change.fields().collect::<Vec<_>>()[..] else {
                panic!("only the title changes");
            };
            actual.title = value;
            verdicts[3] += 1;
        } else if verdict == Verdict::Refused(1) {
            verdicts[1] += 1;
        } else if verdict == Verdict::Unchanged {
            verdicts[2] += 1;
        }
        assert_eq!(
            (actual.title, actual.body),
            (expected.title, expected.body),
            "case {case}"
        );
    }
    assert!(verdicts.into_iter().all(|count| count > 0));
}

#[test]
fn seeded_arguments_are_checked_before_reads_and_reset_old_effects() {
    let bytes = notes_form();
    let form = Form::decode(&bytes).unwrap();
    let snapshot = Notes(Note {
        title: "before",
        body: "",
    });
    let args = [Value::Text("note"), Value::Text("after")];
    let mut out = Evaluation::new();
    for invalid in [
        &args[..1],
        &[
            Value::Text("note"),
            Value::Text("after"),
            Value::Bool(false),
        ],
        &[Value::Text("note"), Value::Int(5)],
        &[Value::Int(5), Value::Text("after")],
    ] {
        assert_eq!(
            evaluate(&form, &args, &snapshot, &mut out),
            Ok(Verdict::Changed)
        );
        assert_eq!(
            evaluate(&form, invalid, &snapshot, &mut out),
            Ok(Verdict::Arguments)
        );
        assert_eq!(out.verdict(), Some(Verdict::Arguments));
        assert_eq!((out.reads().count(), out.changes().count()), (0, 0));
    }
}

#[test]
fn seeded_notes_fields_are_encoded_once_at_every_alignment() {
    let bytes = notes_form();
    assert_eq!(bytes.len(), 53);
    assert_eq!(&bytes[bytes.len() - 5..], &[1, 2, 0, 0, 0]);
    let expected = Form::decode(&bytes).unwrap();
    let truncated = &bytes[..bytes.len() - 1];
    let last = expected.instructions().count() as u16 - 1;
    assert_eq!(
        Form::decode(truncated).unwrap_err(),
        exact_operation::form::Refusal {
            at: Some(last),
            kind: exact_operation::form::Kind::Encoding
        }
    );
    let mut storage = [0; 53 + 3];
    for start in 0..4 {
        storage[start..start + bytes.len()].copy_from_slice(&bytes);
        let shifted = without_alloc(|| Form::decode(&storage[start..start + bytes.len()])).unwrap();
        assert!(shifted.instructions().eq(expected.instructions()));
        assert_eq!(shifted.instructions().last(), Some(set(0, &[2])));
    }
}

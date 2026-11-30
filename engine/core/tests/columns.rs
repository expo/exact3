//! Carried columns in the hostless core (LLP 1190 C4): a node holds a column only while
//! one is set, the delta carries the set after the node's other fields, each kind takes
//! the operands the current engine's rule gives it, and a refused turn restores the set.
//! Each law is run on the link a product names and must fail on a link seeded against it.
use exact_core::scene_delta::columns::{link, Intern, Kind, Link, Set, Value};
use exact_core::scene_delta::Operand;
use exact_core::{CoreFault, CoreSession, SlotId};
use std::rc::Rc;

fn number(n: f64, out: &mut String) {
    out.push_str(&format!("#{n}"));
}
const REAL: Link = link(number);

/// A session holds no link: each write of a column names the link it is written through.
fn session() -> (CoreSession, [SlotId; 3]) {
    let mut s = CoreSession::new(1);
    s.set_layout_factory(Some(exact_core_layout::driver_all_without_inline));
    let nodes = s
        .turn(|t| {
            Ok([
                t.create_text("a")?,
                t.create_text("b")?,
                t.create_text("c")?,
            ])
        })
        .unwrap();
    let cold = s.take_revision().unwrap();
    s.acknowledge(cold.epoch).unwrap();
    (s, nodes)
}

/// The next revision's bytes, acknowledged; none where nothing is pending.
fn taken(s: &mut CoreSession) -> Vec<u8> {
    let Some(r) = s.take_revision() else {
        return vec![];
    };
    let bytes = r.delta.encode().unwrap();
    s.acknowledge(r.epoch).unwrap();
    bytes
}

fn rows(s: &CoreSession, id: SlotId) -> Vec<(u16, Value)> {
    let node = s.reader().get(id).unwrap();
    node.properties
        .carried()
        .map_or(vec![], |set| set.rows().to_vec())
}

/// The laws a link fails, by name.
fn broken(columns: Link) -> Vec<&'static str> {
    let mut failed = vec![];
    let mut law = |name: &'static str, holds: bool| {
        if !holds {
            failed.push(name);
        }
    };
    let link: &'static Link = Box::leak(Box::new(columns));
    let (mut s, [a, b, _]) = session();
    // Columns written out of order, of every kind.
    s.turn(|t| {
        t.set_column(link, a, 40, Kind::Float, Some(Operand::Number(2.5)))?;
        t.set_column(link, a, 7, Kind::Bool, Some(Operand::Bool(true)))?;
        t.set_column(link, a, 9, Kind::Int, Some(Operand::Number(-3.)))?;
        t.set_column(link, a, 8, Kind::Str, Some(Operand::Text("word")))?;
        t.set_column(link, a, 30, Kind::Str, Some(Operand::Number(12.)))
    })
    .unwrap();
    let text = |s: &CoreSession, at: usize| match &rows(s, a)[at].1 {
        Value::Str(text) => text.try_string().unwrap(),
        other => format!("{other:?}"),
    };
    let held = rows(&s, a);
    let ordinals: Vec<u16> = held.iter().map(|r| r.0).collect();
    law("ordinal order", ordinals == [7, 8, 9, 30, 40]);
    law(
        "kinds",
        held.len() == 5
            && held[0].1 == Value::Bool(true)
            && text(&s, 1) == "word"
            && held[2].1 == Value::Int(-3)
            && text(&s, 3) == "#12"
            && held[4].1 == Value::Float(2.5f64.to_bits()),
    );
    // The wire: the node's tag says fields follow, bit 15 of the mask says a byte names
    // what follows the strings, here the columns (2), and each column is its ordinal,
    // kind and value.
    let mut expected = vec![0x82];
    for n in [a.slot, a.generation, 1] {
        expected.extend(n.to_le_bytes());
    }
    expected.push(b'a');
    expected.extend(0x8000u16.to_le_bytes());
    expected.push(2);
    expected.extend(5u16.to_le_bytes());
    expected.extend([7, 0, 1, 1]);
    expected.extend([8, 0, 0, 4, 0, 0, 0]);
    expected.extend(b"word");
    expected.extend([9, 0, 2]);
    expected.extend((-3i64).to_le_bytes());
    expected.extend([30, 0, 0, 3, 0, 0, 0]);
    expected.extend(b"#12");
    expected.extend([40, 0, 3]);
    expected.extend(2.5f64.to_bits().to_le_bytes());
    law("wire", taken(&mut s) == expected);
    // A node that sets none holds none, and no node pays for another's.
    law(
        "held only where set",
        s.reader().get(b).unwrap().properties.carried().is_none()
            && format!("{:?}", s.reader().get(b).unwrap().properties) == "{}",
    );
    // An equal write changes nothing and publishes nothing.
    s.turn(|t| t.set_column(link, a, 7, Kind::Bool, Some(Operand::Bool(true))))
        .unwrap();
    law("equal write", s.take_revision().is_none());
    // A changed value replaces the column.
    s.turn(|t| t.set_column(link, a, 8, Kind::Str, Some(Operand::Text("next"))))
        .unwrap();
    law("replaced", text(&s, 1) == "next" && rows(&s, a).len() == 5);
    taken(&mut s);
    // A refused turn leaves the set as it was, and the next turn runs.
    let before = s.reader().get(a);
    let stale = SlotId {
        generation: b.generation + 1,
        ..b
    };
    let refused = s.turn(|t| {
        t.set_column(link, a, 8, Kind::Str, Some(Operand::Text("lost")))?;
        t.set_column(link, a, 50, Kind::Bool, Some(Operand::Bool(false)))?;
        t.set_text(stale, "stale")
    });
    law(
        "refusal restores",
        refused.is_err() && s.reader().get(a) == before && s.take_revision().is_none(),
    );
    let held_before = rows(&s, a);
    let text_before = before.as_ref().unwrap().text.try_string().unwrap();
    // An operand of another kind refuses its own write and nothing else in the turn: the
    // column is unset and the text the turn also writes stands.
    for (kind, operand) in [
        (Kind::Bool, Operand::Text("true")),
        (Kind::Int, Operand::Number(2.5)),
        (Kind::Int, Operand::Number(f64::NAN)),
        (Kind::Int, Operand::Number(1.0e19)),
        (Kind::Float, Operand::Bool(true)),
        (Kind::Str, Operand::Bool(true)),
    ] {
        let word = format!("{kind:?}");
        let held = s.turn(|t| {
            let held = t.set_column(link, a, 60, kind, Some(operand))?;
            t.set_text(a, &word)?;
            Ok(held)
        });
        let now = s.reader().get(a).unwrap();
        law(
            "other kinds refused",
            held == Ok(false) && rows(&s, a) == held_before && now.text == word.as_str(),
        );
    }
    s.turn(|t| t.set_text(a, &text_before)).unwrap();
    taken(&mut s);
    // Clearing every column leaves a node that holds none: its update is a bare node's.
    s.turn(|t| {
        for column in [7, 8, 9, 30, 40] {
            t.set_column(link, a, column, Kind::Bool, None)?;
        }
        Ok(())
    })
    .unwrap();
    let cleared = taken(&mut s);
    law(
        "cleared holds none",
        rows(&s, a).is_empty()
            && format!("{:?}", s.reader().get(a).unwrap().properties) == "{}"
            && cleared.first() == Some(&0x02)
            && cleared.len() == 14,
    );
    failed
}

#[test]
fn a_node_holds_a_column_only_while_one_is_set() {
    assert_eq!(broken(REAL), Vec::<&str>::new());
}

/// A write to a field of the node's own, beside a set, keeps the set: the record that
/// holds a set holds the link that built it, and the next record is built through it.
#[test]
fn a_field_written_beside_a_set_keeps_the_set() {
    let link: &'static Link = Box::leak(Box::new(REAL));
    let (mut s, [a, ..]) = session();
    s.turn(|t| t.set_column(link, a, 7, Kind::Bool, Some(Operand::Bool(true))))
        .unwrap();
    let held = rows(&s, a);
    assert_eq!(held, [(7, Value::Bool(true))]);
    s.turn(|t| t.set_role(a, Some(3))).unwrap();
    let node = s.reader().get(a).unwrap();
    assert_eq!(node.properties.role(), Some(3));
    assert_eq!(rows(&s, a), held);
    s.turn(|t| t.set_role(a, None)).unwrap();
    assert_eq!(rows(&s, a), held);
    // A refused value's line is the link's, read from the turn's writes.
    let mut lines = vec![];
    s.turn(|t| {
        t.set_column(link, a, 9, Kind::Int, Some(Operand::Number(2.5)))?;
        t.unset_lines(&mut lines);
        Ok(())
    })
    .unwrap();
    assert_eq!(lines, [String::new()]);
}

#[test]
fn each_law_refuses_its_seeded_link() {
    fn kept(
        current: &mut Option<Rc<dyn Set>>,
        column: u16,
        value: Option<&Value>,
    ) -> Result<(), CoreFault> {
        match value {
            Some(_) => (REAL.write)(current, column, value),
            None => Ok(()),
        }
    }
    fn first(
        current: &mut Option<Rc<dyn Set>>,
        column: u16,
        value: Option<&Value>,
    ) -> Result<(), CoreFault> {
        if current
            .as_ref()
            .is_some_and(|set| set.get(column).is_some())
            && value.is_some()
        {
            return Ok(());
        }
        (REAL.write)(current, column, value)
    }
    fn truncated(
        link: &Link,
        kind: Kind,
        operand: Operand<'_>,
        intern: Intern<'_>,
    ) -> Result<Value, CoreFault> {
        match (kind, operand) {
            (Kind::Int, Operand::Number(n)) if n.is_finite() => Ok(Value::Int(n as i64)),
            _ => (REAL.value)(link, kind, operand, intern),
        }
    }
    fn worded(
        link: &Link,
        kind: Kind,
        operand: Operand<'_>,
        intern: Intern<'_>,
    ) -> Result<Value, CoreFault> {
        match (kind, operand) {
            (Kind::Bool, Operand::Text(word)) => Ok(Value::Bool(word == "true")),
            _ => (REAL.value)(link, kind, operand, intern),
        }
    }
    let seeds: [(&str, Link, &[&str]); 5] = [
        (
            "a cleared column stays",
            Link {
                write: kept,
                ..REAL
            },
            &["cleared holds none"],
        ),
        (
            "a column keeps its first value",
            Link {
                write: first,
                ..REAL
            },
            &["replaced"],
        ),
        (
            "an integer column takes a fraction",
            Link {
                value: truncated,
                ..REAL
            },
            &["other kinds refused"],
        ),
        (
            "a boolean column takes a word",
            Link {
                value: worded,
                ..REAL
            },
            &["other kinds refused"],
        ),
        (
            "a number is shown another way",
            link(|n, out| out.push_str(&n.to_string())),
            &["kinds", "wire"],
        ),
    ];
    for (name, seeded, laws) in seeds {
        // The first law a seed breaks is its own; what it leaves behind may break later ones.
        let failed = broken(seeded);
        assert_eq!(failed.first(), laws.first(), "{name}: {failed:?}");
        assert!(
            laws.iter().all(|law| failed.contains(law)),
            "{name}: {failed:?}"
        );
    }
}

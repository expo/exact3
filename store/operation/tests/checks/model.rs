use super::*;
use exact_operation::form::{Checked, MAX_KEY_ARITY, MAX_READS};
use std::collections::BTreeMap;

mod oracle {
    use crate::Value;
    use std::collections::BTreeMap;

    #[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
    pub enum Term<'a> {
        Text(&'a str),
        Int(i64),
        Bool(bool),
    }

    impl<'a> From<Value<'a>> for Term<'a> {
        fn from(value: Value<'a>) -> Self {
            match value {
                Value::Text(value) => Self::Text(value),
                Value::Int(value) => Self::Int(value),
                Value::Bool(value) => Self::Bool(value),
            }
        }
    }

    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub enum Kind {
        Text,
        Int,
        Bool,
    }

    pub fn kind(value: Value<'_>) -> Kind {
        match value {
            Value::Text(_) => Kind::Text,
            Value::Int(_) => Kind::Int,
            Value::Bool(_) => Kind::Bool,
        }
    }

    #[derive(Clone, Copy)]
    pub enum Relation {
        Eq,
        Ne,
        Lt,
        Le,
        Gt,
        Ge,
    }

    pub enum Expr<'a> {
        Argument(u8),
        Literal(Value<'a>),
        Field { slot: u8, number: u32, kind: Kind },
        Bytes(Box<Self>),
        Compare(Relation, Box<Self>, Box<Self>),
        Both(Box<Self>, Box<Self>),
        Either(Box<Self>, Box<Self>),
        Not(Box<Self>),
    }

    pub enum Stmt<'a> {
        Require(Expr<'a>, u8),
        Read {
            collection: u16,
            terms: Vec<Expr<'a>>,
            slot: u8,
            absent: u8,
        },
        Set {
            collection: u16,
            slot: u8,
            fields: Vec<(u32, Expr<'a>)>,
        },
    }

    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub enum Found {
        Row(usize),
        Absent,
        Outside,
    }

    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub enum Answer {
        Changed,
        Unchanged,
        Refused(u8),
        Outside,
        Stored { slot: u8, field: u32 },
    }

    #[derive(Default)]
    pub struct World<'a> {
        pub index: BTreeMap<u16, BTreeMap<Vec<Term<'a>>, Found>>,
        pub rows: Vec<BTreeMap<u32, Value<'a>>>,
    }

    pub type Read<'a> = (u16, Vec<Term<'a>>, Found);
    pub type Change<'a> = (u16, Vec<Term<'a>>, usize, Vec<(u32, Value<'a>)>);

    #[derive(Debug, PartialEq, Eq)]
    pub struct ResultOfTree<'a> {
        pub answer: Answer,
        pub reads: Vec<Read<'a>>,
        pub changes: Vec<Change<'a>>,
    }

    struct Bound<'a> {
        collection: u16,
        terms: Vec<Term<'a>>,
        row: usize,
    }

    fn expression<'a>(
        expr: &Expr<'a>,
        world: &World<'a>,
        slots: &BTreeMap<u8, Bound<'a>>,
        arguments: &[Value<'a>],
    ) -> Result<Value<'a>, Answer> {
        let sub = |expr| expression(expr, world, slots, arguments);
        let b = |v| match v {
            Value::Bool(value) => value,
            _ => unreachable!(),
        };
        Ok(match expr {
            Expr::Argument(index) => arguments[*index as usize],
            Expr::Literal(value) => *value,
            Expr::Field {
                slot,
                number,
                kind: expected,
            } => {
                let row = slots[slot].row;
                *world.rows[row]
                    .get(number)
                    .filter(|&&value| kind(value) == *expected)
                    .ok_or(Answer::Stored {
                        slot: *slot,
                        field: *number,
                    })?
            }
            Expr::Bytes(text) => {
                let Value::Text(text) = sub(text)? else {
                    unreachable!()
                };
                Value::Int(text.len() as i64)
            }
            Expr::Compare(relation, left, right) => {
                let left = sub(left)?;
                let right = sub(right)?;
                Value::Bool(match relation {
                    Relation::Eq => left == right,
                    Relation::Ne => left != right,
                    relation => {
                        let (Value::Int(left), Value::Int(right)) = (left, right) else {
                            unreachable!()
                        };
                        match relation {
                            Relation::Lt => left < right,
                            Relation::Le => left <= right,
                            Relation::Gt => left > right,
                            Relation::Ge => left >= right,
                            Relation::Eq | Relation::Ne => unreachable!(),
                        }
                    }
                })
            }
            Expr::Both(left, right) => Value::Bool(b(sub(left)?) & b(sub(right)?)),
            Expr::Either(left, right) => Value::Bool(b(sub(left)?) | b(sub(right)?)),
            Expr::Not(value) => Value::Bool(!b(sub(value)?)),
        })
    }

    pub fn decide<'a>(
        program: &[Stmt<'a>],
        arguments: &[Value<'a>],
        world: &World<'a>,
    ) -> ResultOfTree<'a> {
        let mut reads = Vec::new();
        let mut slots = BTreeMap::new();
        let mut edited = world.rows.clone();
        let mut order: Vec<(Bound<'a>, Vec<u32>)> = Vec::new();
        let mut run = || -> Result<(), Answer> {
            for stmt in program {
                match stmt {
                    Stmt::Require(condition, code) => {
                        if expression(condition, world, &slots, arguments)? == Value::Bool(false) {
                            return Err(Answer::Refused(*code));
                        }
                    }
                    Stmt::Read {
                        collection,
                        terms,
                        slot,
                        absent,
                    } => {
                        let terms = terms
                            .iter()
                            .map(|term| expression(term, world, &slots, arguments).map(Term::from))
                            .collect::<Result<Vec<_>, _>>()?;
                        let found = world
                            .index
                            .get(collection)
                            .and_then(|keys| keys.get(&terms))
                            .copied()
                            .unwrap_or(Found::Absent);
                        reads.push((*collection, terms.clone(), found));
                        let row = match found {
                            Found::Absent => return Err(Answer::Refused(*absent)),
                            Found::Outside => return Err(Answer::Outside),
                            Found::Row(row) => row,
                        };
                        slots.insert(
                            *slot,
                            Bound {
                                collection: *collection,
                                terms,
                                row,
                            },
                        );
                    }
                    Stmt::Set {
                        collection,
                        slot,
                        fields,
                    } => {
                        let Bound {
                            collection: bound,
                            terms,
                            row,
                        } = &slots[slot];
                        assert_eq!(collection, bound);
                        let index = order.iter().position(|(existing, _)| existing.row == *row);
                        let index = index.unwrap_or_else(|| {
                            order.push((
                                Bound {
                                    collection: *bound,
                                    terms: terms.clone(),
                                    row: *row,
                                },
                                Vec::new(),
                            ));
                            order.len() - 1
                        });
                        let values = fields
                            .iter()
                            .map(|(_, expr)| expression(expr, world, &slots, arguments))
                            .collect::<Result<Vec<_>, _>>()?;
                        for ((number, _), value) in fields.iter().zip(values) {
                            if !world.rows[*row]
                                .get(number)
                                .is_some_and(|&old| kind(old) == kind(value))
                            {
                                return Err(Answer::Stored {
                                    slot: *slot,
                                    field: *number,
                                });
                            }
                            if !order[index].1.contains(number) {
                                order[index].1.push(*number);
                            }
                            edited[*row].insert(*number, value);
                        }
                    }
                }
            }
            Ok(())
        };
        if let Err(answer) = run() {
            return ResultOfTree {
                answer,
                reads,
                changes: Vec::new(),
            };
        }
        let changes: Vec<_> = order
            .into_iter()
            .filter_map(|(bound, order)| {
                let fields: Vec<_> = order
                    .into_iter()
                    .filter_map(|number| {
                        let value = edited[bound.row][&number];
                        (world.rows[bound.row][&number] != value).then_some((number, value))
                    })
                    .collect();
                (!fields.is_empty()).then_some((bound.collection, bound.terms, bound.row, fields))
            })
            .collect();
        let answer = if changes.is_empty() {
            Answer::Unchanged
        } else {
            Answer::Changed
        };
        ResultOfTree {
            answer,
            reads,
            changes,
        }
    }
}

use oracle::{Answer, Expr, Found, Kind, Relation, ResultOfTree, Stmt, Term, World};

fn typ(kind: Kind) -> Type {
    match kind {
        Kind::Text => Type::Text,
        Kind::Int => Type::Int,
        Kind::Bool => Type::Bool,
    }
}

fn lower_expr<'a>(expr: &Expr<'a>, out: &mut Vec<Instruction<'a>>) {
    let binary = |left, right, op, out: &mut Vec<_>| {
        lower_expr(left, out);
        lower_expr(right, out);
        out.push(op);
    };
    let op = match expr {
        Expr::Argument(index) => Instruction::Param(*index),
        Expr::Literal(Value::Text(value)) => Instruction::Text(value),
        Expr::Literal(Value::Int(value)) => Instruction::Int(*value),
        Expr::Literal(Value::Bool(value)) => Instruction::Bool(*value),
        Expr::Field { slot, number, kind } => field(*slot, *number, typ(*kind)),
        Expr::Bytes(text) => {
            lower_expr(text, out);
            Instruction::Bytes
        }
        Expr::Compare(relation, left, right) => {
            let kind = match relation {
                Relation::Eq => Compare::Eq,
                Relation::Ne => Compare::Ne,
                Relation::Lt => Compare::Lt,
                Relation::Le => Compare::Le,
                Relation::Gt => Compare::Gt,
                Relation::Ge => Compare::Ge,
            };
            return binary(left, right, Instruction::Compare(kind), out);
        }
        Expr::Both(left, right) => return binary(left, right, Instruction::And, out),
        Expr::Either(left, right) => return binary(left, right, Instruction::Or, out),
        Expr::Not(value) => {
            lower_expr(value, out);
            Instruction::Not
        }
    };
    out.push(op);
}

fn lower<'a>(program: &'a [Stmt<'a>], args: &[Value<'a>], start: u64) -> Vec<u8> {
    let params: Vec<_> = args.iter().map(|&value| typ(oracle::kind(value))).collect();
    let mut builder = exact_operation::form::Builder::new(&params, 4);
    for stmt in program {
        let mut code = Vec::new();
        let mut numbers = Vec::new();
        match stmt {
            Stmt::Require(expr, code_number) => {
                lower_expr(expr, &mut code);
                code.push(Instruction::Require { code: *code_number });
            }
            Stmt::Read {
                collection,
                terms,
                slot,
                absent,
            } => {
                for term in terms {
                    lower_expr(term, &mut code);
                }
                code.push(key(*collection, terms.len() as u8, *slot, *absent));
            }
            Stmt::Set {
                collection,
                slot,
                fields,
            } => {
                for (field, expr) in fields {
                    lower_expr(expr, &mut code);
                    numbers.push(*field);
                }
                code.push(Instruction::Set {
                    collection: *collection,
                    slot: *slot,
                    fields: Fields::new(&numbers),
                });
            }
        }
        for instruction in code {
            builder
                .push(instruction)
                .unwrap_or_else(|error| panic!("starting number {start}: {error:?}"));
        }
    }
    builder
        .finish()
        .unwrap_or_else(|error| panic!("starting number {start}: {error:?}"))
}

impl<'a> Reads<'a> for World<'a> {
    type Row = usize;
    type Error = Infallible;

    fn key(
        &self,
        collection: u16,
        values: &[Value<'a>],
    ) -> Result<Held<Option<usize>>, Infallible> {
        let mut terms = [Term::Bool(false); MAX_KEY_ARITY];
        for (term, &value) in terms.iter_mut().zip(values) {
            *term = value.into();
        }
        Ok(lookup(self, collection, &terms[..values.len()]))
    }

    fn field(&self, row: usize, field: u32) -> Option<Value<'a>> {
        self.rows[row].get(&field).copied()
    }
}

fn lookup(world: &World<'_>, collection: u16, terms: &[Term<'_>]) -> Held<Option<usize>> {
    match world
        .index
        .get(&collection)
        .and_then(|keys| keys.get(terms))
    {
        Some(Found::Row(row)) => Held::Yes(Some(*row)),
        Some(Found::Outside) => Held::NotHeld,
        Some(Found::Absent) | None => Held::Yes(None),
    }
}

fn value(random: &mut Number, field: u32) -> Value<'static> {
    match field % 3 {
        0 => Value::Int(random.pick(5) as i64),
        1 => Value::Text(["", "a", "é", "界𐐷"][random.pick(4)]),
        _ => Value::Bool(random.pick(2) != 0),
    }
}

fn terms(key: i64, size: usize) -> Vec<Value<'static>> {
    [
        Value::Int(key),
        Value::Text("key"),
        Value::Bool(false),
        Value::Int(0),
    ][..size]
        .to_vec()
}

fn generated_world(random: &mut Number, arity: usize) -> World<'static> {
    let mut world = World::default();
    for collection in 0..2 {
        let mut index = std::collections::BTreeMap::new();
        for key in 0..8 {
            let found = match random.pick(12) {
                0 => Found::Outside,
                1 => Found::Absent,
                _ => {
                    let row = world.rows.len();
                    let mut fields = std::collections::BTreeMap::new();
                    for field in 0..5 {
                        let kind = match random.pick(18) {
                            0 => continue,
                            1 => field + 1,
                            _ => field,
                        };
                        fields.insert(field, value(random, kind));
                    }
                    world.rows.push(fields);
                    Found::Row(row)
                }
            };
            index.insert(
                terms(key, arity).into_iter().map(Term::from).collect(),
                found,
            );
        }
        world.index.insert(collection, index);
    }
    world
}

fn comparison_tree(random: &mut Number, slot: u8) -> Expr<'static> {
    let tree = match random.pick(7) {
        0 => Expr::Compare(
            Relation::Eq,
            Box::new(Expr::Argument(1)),
            Box::new(Expr::Literal(Value::Text("a"))),
        ),
        1 => Expr::Compare(
            Relation::Ne,
            Box::new(Expr::Field {
                slot,
                number: 2,
                kind: Kind::Bool,
            }),
            Box::new(Expr::Literal(Value::Bool(true))),
        ),
        2..=5 => {
            let relation = [Relation::Lt, Relation::Le, Relation::Gt, Relation::Ge][random.pick(4)];
            let left = Expr::Bytes(Box::new(Expr::Argument(1)));
            let right = Expr::Literal(Value::Int(random.pick(5) as i64));
            Expr::Compare(relation, Box::new(left), Box::new(right))
        }
        _ => Expr::Literal(Value::Bool(true)),
    };
    let flag = || Box::new(Expr::Argument(2));
    match random.pick(4) {
        0 => Expr::Not(Box::new(tree)),
        1 => Expr::Both(Box::new(tree), flag()),
        2 => Expr::Either(Box::new(tree), flag()),
        _ => tree,
    }
}

fn generated_program(random: &mut Number, key_id: i64, arity: usize) -> Vec<Stmt<'static>> {
    let mut program = Vec::new();
    if random.pick(4) == 0 {
        program.push(Stmt::Require(Expr::Argument(2), 0));
    }
    let collections = [0, u16::from(random.pick(4) == 0), 1];
    let read_count = 1 + random.pick(3);
    for (slot, &collection) in collections[..read_count].iter().enumerate() {
        let key = if slot == 0 || random.pick(2) == 0 {
            key_id
        } else {
            random.pick(9) as i64
        };
        let mut key_terms: Vec<_> = terms(key, arity).into_iter().map(Expr::Literal).collect();
        if key == key_id && random.pick(2) == 0 {
            key_terms[0] = Expr::Argument(0);
        }
        program.push(Stmt::Read {
            collection,
            terms: key_terms,
            slot: slot as u8,
            absent: 1 + slot as u8,
        });
    }
    if random.pick(3) == 0 {
        program.push(Stmt::Require(comparison_tree(random, 0), 0));
    }
    for index in 0..1 + random.pick(5) {
        let slot = random.pick(read_count);
        let start = random.pick(5) as u32;
        let fields = if index == 0 && random.pick(8) == 0 {
            vec![
                (7, Expr::Argument(0)),
                (
                    8,
                    Expr::Field {
                        slot: slot as u8,
                        number: 99,
                        kind: Kind::Int,
                    },
                ),
            ]
        } else {
            let mut fields: Vec<_> = (0..1 + random.pick(3))
                .map(|offset| {
                    let field = (start + 2 * offset as u32) % 5;
                    let kind = if random.pick(14) == 0 {
                        field + 1
                    } else {
                        field
                    };
                    let source = match random.pick(4) {
                        0 => Expr::Argument((kind % 3) as u8),
                        1 if index == 0 => Expr::Field {
                            slot: random.pick(read_count) as u8,
                            number: kind % 3,
                            kind: oracle::kind(value(random, kind)),
                        },
                        _ => Expr::Literal(value(random, kind)),
                    };
                    (field, source)
                })
                .collect();
            fields.sort_unstable_by_key(|(field, _)| *field);
            fields
        };
        program.push(Stmt::Set {
            collection: collections[slot],
            slot: slot as u8,
            fields,
        });
    }
    if random.pick(7) == 0 {
        program.push(Stmt::Require(Expr::Argument(2), 0));
    }
    program
}

fn result_of_form<'a>(
    bytes: &'a [u8],
    args: &[Value<'a>],
    world: &World<'a>,
    start: u64,
) -> ResultOfTree<'a> {
    let form = without_alloc(|| Form::decode(bytes))
        .unwrap_or_else(|error| panic!("starting number {start}: {error:?}"));
    let mut evaluation = Evaluation::new();
    let verdict = without_alloc(|| evaluate(&form, args, world, &mut evaluation)).unwrap();
    decision(verdict, &evaluation, start)
}

fn decision<'a>(
    verdict: Verdict,
    evaluation: &Evaluation<'a, usize>,
    start: u64,
) -> ResultOfTree<'a> {
    assert_eq!(
        evaluation.verdict(),
        Some(verdict),
        "starting number {start}"
    );
    let answer = match verdict {
        Verdict::Changed => Answer::Changed,
        Verdict::Unchanged => Answer::Unchanged,
        Verdict::Refused(code) => Answer::Refused(code),
        Verdict::NotHeld => Answer::Outside,
        Verdict::Stored { slot, field } => Answer::Stored { slot, field },
        Verdict::Fault => panic!("starting number {start}: interpreter fault"),
        Verdict::Arguments => panic!("starting number {start}: valid arguments"),
    };
    let reads = evaluation
        .reads()
        .map(|read| {
            let found = match read.found {
                Held::Yes(Some(row)) => Found::Row(row),
                Held::Yes(None) => Found::Absent,
                Held::NotHeld => Found::Outside,
            };
            (
                read.collection,
                read.key.iter().copied().map(Term::from).collect(),
                found,
            )
        })
        .collect();
    let changes = evaluation
        .changes()
        .map(|change| {
            (
                change.collection,
                change.key.iter().copied().map(Term::from).collect(),
                change.row,
                change.fields().collect(),
            )
        })
        .collect();
    ResultOfTree {
        answer,
        reads,
        changes,
    }
}

#[test]
fn seeded_generated_trees_agree_with_the_map_evaluator() {
    let mut observed = [0; 5];
    let mut two_slots_one_row = 0;
    let mut competing_fields = 0;
    for start in 0..20_000 {
        let mut random = Number(start);
        let key_id = random.pick(9) as i64;
        let arity = 1 + random.pick(MAX_KEY_ARITY);
        let args = [
            Value::Int(key_id),
            value(&mut random, 1),
            value(&mut random, 2),
        ];
        let world = generated_world(&mut random, arity);
        let program = generated_program(&mut random, key_id, arity);
        let expected = oracle::decide(&program, &args, &world);
        let bytes = lower(&program, &args, start);
        let actual = result_of_form(&bytes, &args, &world, start);
        assert_eq!(actual, expected, "starting number {start}");

        let checked = Checked::new(bytes.clone()).unwrap();
        let form = without_alloc(|| checked.form());
        let mut scratch = Evaluation::new();
        let cached = without_alloc(|| evaluate(&form, &args, &world, &mut scratch)).unwrap();
        assert_eq!(
            decision(cached, &scratch, start),
            actual,
            "checked form, starting number {start}"
        );

        let retried = lazy_decision(&form, &args, &world, &mut scratch);
        assert_eq!(
            decision(retried, &scratch, start),
            actual,
            "loaded snapshot, starting number {start}"
        );

        observed[match actual.answer {
            Answer::Changed => 0,
            Answer::Unchanged => 1,
            Answer::Refused(_) => 2,
            Answer::Outside => 3,
            Answer::Stored { .. } => 4,
        }] += 1;
        if matches!(actual.answer, Answer::Stored { field: 99, .. }) {
            competing_fields += 1;
        }
        if matches!(actual.answer, Answer::Changed | Answer::Unchanged) {
            let set_slot = |slot| {
                program.iter().any(
                    |stmt| matches!(stmt, Stmt::Set { slot: set, .. } if *set as usize == slot),
                )
            };
            for (slot, read) in actual
                .reads
                .iter()
                .enumerate()
                .filter(|(slot, _)| set_slot(*slot))
            {
                if actual.reads[..slot]
                    .iter()
                    .enumerate()
                    .any(|(earlier, other)| set_slot(earlier) && other == read)
                {
                    two_slots_one_row += 1;
                }
            }
        }
    }
    assert!(observed.into_iter().all(|count| count > 0));
    assert!(two_slots_one_row > 0);
    assert!(competing_fields > 0);
}

#[test]
fn seeded_set_sources_run_before_destination_fields() {
    let world = World {
        index: [(7, [(vec![Term::Int(1)], Found::Row(0))].into())].into(),
        rows: vec![Default::default()],
    };
    let program = [
        Stmt::Read {
            collection: 7,
            terms: vec![Expr::Literal(Value::Int(1))],
            slot: 0,
            absent: 0,
        },
        Stmt::Set {
            collection: 7,
            slot: 0,
            fields: vec![
                (7, Expr::Literal(Value::Int(9))),
                (
                    8,
                    Expr::Field {
                        slot: 0,
                        number: 99,
                        kind: Kind::Int,
                    },
                ),
            ],
        },
    ];
    let bytes = lower(&program, &[], 0);
    let actual = result_of_form(&bytes, &[], &world, 0);
    assert_eq!(actual.answer, Answer::Stored { slot: 0, field: 99 });
    assert_eq!(oracle::decide(&program, &[], &world), actual);
}

#[test]
fn seeded_stored_refusal_identifies_slot() {
    let mut world = World {
        index: [
            (7, [(vec![Term::Int(1)], Found::Row(0))].into()),
            (8, [(vec![Term::Int(1)], Found::Row(1))].into()),
        ]
        .into(),
        rows: vec![Default::default(), Default::default()],
    };
    let bytes = build(
        &[],
        1,
        &[
            Instruction::Int(1),
            key(7, 1, 0, 0),
            Instruction::Int(1),
            key(8, 1, 1, 0),
            Instruction::Int(1),
            Instruction::Set {
                collection: 7,
                slot: 0,
                fields: Fields::new(&[0]),
            },
            Instruction::Int(1),
            Instruction::Set {
                collection: 8,
                slot: 1,
                fields: Fields::new(&[0]),
            },
        ],
    );
    let form = Form::decode(&bytes).unwrap();
    let mut out = Evaluation::new();
    for slot in 0..2 {
        let other = 1 - usize::from(slot);
        world.rows[other].insert(0, Value::Int(0));
        assert_eq!(
            evaluate(&form, &[], &world, &mut out),
            Ok(Verdict::Stored { slot, field: 0 })
        );
        assert_eq!(out.reads().count(), 2);
        assert!(out.changes().next().is_none());
        world.rows[other].clear();
    }
}

#[derive(Debug, PartialEq, Eq, PartialOrd, Ord)]
struct Missing<'a> {
    collection: u16,
    terms: Vec<Term<'a>>,
}

#[derive(Default)]
struct Loaded<'a> {
    keys: BTreeMap<Missing<'a>, Held<Option<usize>>>,
    rows: BTreeMap<usize, BTreeMap<u32, Value<'a>>>,
}

impl<'a> Reads<'a> for Loaded<'a> {
    type Row = usize;
    type Error = Missing<'a>;

    fn key(
        &self,
        collection: u16,
        values: &[Value<'a>],
    ) -> Result<Held<Option<usize>>, Self::Error> {
        let missing = Missing {
            collection,
            terms: values.iter().copied().map(Term::from).collect(),
        };
        self.keys.get(&missing).copied().ok_or(missing)
    }

    fn field(&self, row: usize, field: u32) -> Option<Value<'a>> {
        self.rows[&row].get(&field).copied()
    }
}

fn lazy_decision<'a>(
    form: &Form<'a>,
    args: &[Value<'a>],
    world: &World<'a>,
    out: &mut Evaluation<'a, usize>,
) -> Verdict {
    let mut snapshot = Loaded::default();
    for retries in 0..=MAX_READS {
        match evaluate(form, args, &snapshot, out) {
            Ok(verdict) => {
                assert!(retries <= snapshot.keys.len());
                assert!(snapshot.keys.len() <= out.reads().count());
                return verdict;
            }
            Err(missing) => {
                assert_eq!(out.verdict(), None);
                assert_eq!((out.reads().count(), out.changes().count()), (0, 0));
                let found = lookup(world, missing.collection, &missing.terms);
                if let Held::Yes(Some(row)) = found {
                    snapshot.rows.insert(row, world.rows[row].clone());
                }
                assert!(snapshot.keys.insert(missing, found).is_none());
            }
        }
    }
    panic!("more than one retry per loaded key");
}

struct Failing {
    fail_at: usize,
    calls: Cell<usize>,
}

impl<'a> Reads<'a> for Failing {
    type Row = i64;
    type Error = usize;

    fn key(&self, _: u16, values: &[Value<'a>]) -> Result<Held<Option<i64>>, usize> {
        let call = self.calls.get() + 1;
        self.calls.set(call);
        if call == self.fail_at {
            return Err(call);
        }
        let [Value::Int(key)] = values else {
            panic!("expected numeric key")
        };
        Ok(Held::Yes(Some(*key)))
    }

    fn field(&self, _: i64, _: u32) -> Option<Value<'a>> {
        Some(Value::Int(0))
    }
}

#[test]
fn seeded_each_key_error_clears_the_evaluation_and_allows_reuse() {
    let code: Vec<_> = (0..MAX_READS)
        .flat_map(|slot| [Instruction::Int(slot as i64), key(0, 1, slot as u8, 0)])
        .chain([Instruction::Int(1), set(0, &[2])])
        .collect();
    let bytes = build(&[], 1, &code);
    let form = Form::decode(&bytes).unwrap();
    let valid = Failing {
        fail_at: 0,
        calls: Cell::new(0),
    };
    let mut out = Evaluation::new();
    assert_eq!(out.verdict(), None);
    assert_eq!(evaluate(&form, &[], &valid, &mut out), Ok(Verdict::Changed));
    for n in 1..=MAX_READS {
        let failing = Failing {
            fail_at: n,
            calls: Cell::new(0),
        };
        assert_eq!(evaluate(&form, &[], &failing, &mut out), Err(n));
        assert_eq!(failing.calls.get(), n);
        assert_eq!(out.verdict(), None);
        assert_eq!((out.reads().count(), out.changes().count()), (0, 0));
        assert_eq!(evaluate(&form, &[], &valid, &mut out), Ok(Verdict::Changed));
        assert_eq!(out.verdict(), Some(Verdict::Changed));
        assert!(out
            .reads()
            .map(|read| read.found)
            .eq((0..MAX_READS).map(|row| Held::Yes(Some(row as i64)))));
        let mut changes = out.changes();
        let change = changes.next().unwrap();
        assert_eq!(change.row, 0);
        assert!(change.fields().eq([(2, Value::Int(1))]));
        assert!(changes.next().is_none());
    }
}

#[test]
fn seeded_checked_refuses_the_same_packets() {
    let mut bytes = lower(&[], &[], 0);
    bytes.push(0);
    let error = Form::decode(&bytes).unwrap_err();
    assert_eq!(Checked::new(bytes).unwrap_err(), error);
}

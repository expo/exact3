//! The launch set over plans built as the compiler writes Notes (LLP 1162.000 D3): the rows
//! and refusals it derives, each seed a set the check refuses, and its cost law. The
//! equality with what `Open` asks is `exact-loader`'s `launch` test, over compiled apps.
use exact_plan::asm::Asm;
use exact_plan::builder::PlanBuilder;
use exact_plan::launch_set::{Index, Launch, LaunchRow, LaunchSet, Lookup, Reads, LAUNCH_ROWS};
use exact_plan::{FetchesRow, Opcode, Plan, SlotsId, Stdlib, StrId, TypeKind, Value};
use std::alloc::{GlobalAlloc, Layout, System};
use std::cell::Cell;

type Set = LaunchSet<String>;

fn literal(v: Value) -> Launch {
    Launch::Literal(v)
}

fn text(s: &str) -> Launch {
    literal(Value::str(s))
}

/// What Notes' plan holds, as the compiler wrote it: `isOpen`, `openId`, `list`, `detail`,
/// and `rename` (`PATCH`, a JSON body) for `extra` to ask from a resource; then `extra`
/// adds rows given the router slot.
fn notes(extra: impl FnOnce(&mut PlanBuilder, SlotsId)) -> Plan {
    let mut b = PlanBuilder::new(0, 1);
    let (string, boolean) = (b.primitive(TypeKind::String), b.primitive(TypeKind::Bool));
    let unit = b.constant(&Value::Unit);
    let router = b.record("Router", &[("tab", string)]);
    let nav = b.slot("nav", router, unit);
    b.set_router(nav);
    let notes = b.route("notes", "/", None, false, false);
    b.route("note", "/notes/:id", Some(notes), false, false);
    b.route("notfound", "", None, false, true);
    let (note, empty) = (b.str("note"), b.str(""));
    let mut a = Asm::new();
    let (no, end) = (a.label(), a.label());
    a.load_slot(nav).call(Stdlib::Top).field(1).str(note);
    a.simple(Opcode::Eq)
        .bind_local()
        .load_local(0)
        .jump_if_false(no)
        .drop_local();
    a.load_slot(nav)
        .call(Stdlib::Top)
        .field(4)
        .field(0)
        .str(empty)
        .simple(Opcode::Ne);
    a.jump(end).place(no).load_local(0).drop_local().place(end);
    let is_open = b.code(a);
    let is_open = b.derive("isOpen", boolean, is_open);
    let mut a = Asm::new();
    a.load_slot(nav).call(Stdlib::Top).field(4).field(0);
    let open_id = b.code(a);
    let open_id = b.derive("openId", string, open_id);
    for (name, params, method, url, body) in [
        (
            "allNotes",
            &[][..],
            "GET",
            "https://notes.example/notes",
            "",
        ),
        (
            "oneNote",
            &["id"][..],
            "GET",
            "https://notes.example/notes/{id}",
            "",
        ),
        (
            "rename",
            &["id"][..],
            "PATCH",
            "https://notes.example/notes/{id}",
            "json",
        ),
    ] {
        let source = b.source(name, &vec![string; params.len()], string);
        let origin = "https://notes.example";
        b.fetch(source, method, url, origin, params, &[], body, "", "");
    }
    b.resource("list", "allNotes", &[], string, None);
    let mut a = Asm::new();
    a.load_derive(open_id);
    let arg = b.code(a);
    let detail = b.resource("detail", "oneNote", &[arg], string, None);
    let mut a = Asm::new();
    a.load_derive(is_open);
    let gate = b.code(a);
    b.set_resource_gate(detail, gate);
    extra(&mut b, nav);
    b.finish().unwrap()
}

/// The check: the set holds rows for exactly `rows`, each a `GET`, and refuses exactly
/// `refused`, each with its reason.
fn holds(set: &Set, rows: &[&str], refused: &[(&str, &str)]) -> Result<(), String> {
    let names: Vec<_> = set.rows.iter().map(|r| r.resource.as_str()).collect();
    let why: Vec<_> = set
        .refused
        .iter()
        .map(|(n, w, _)| (n.as_str(), *w))
        .collect();
    if names != rows || why != refused {
        return Err(format!("rows {names:?}, refused {why:?}"));
    }
    match set.rows.iter().find(|r| r.method != "GET") {
        Some(r) => Err(format!("{} sends {}", r.resource, r.method)),
        None => Ok(()),
    }
}

#[test]
fn notes_derives_its_list_and_its_gated_detail() {
    let set = Set::derive(&notes(|_, _| {}));
    holds(&set, &["list", "detail"], &[]).unwrap();
    let name = Launch::Eq(Box::new(Launch::RouteName), Box::new(text("note")));
    let id = Launch::Eq(Box::new(Launch::Param(0)), Box::new(text("")));
    let gate = Launch::If(
        Box::new(name.clone()),
        Box::new(Launch::Not(Box::new(id))),
        Box::new(name),
    );
    let accept = vec![("Accept".to_string(), "application/json".to_string())];
    let detail = LaunchRow {
        resource: "detail".to_string(),
        source: "oneNote".into(),
        method: "GET".into(),
        url: "https://notes.example/notes/{id}".into(),
        origin: "https://notes.example".into(),
        headers: accept,
        gate,
        args: vec![("id".into(), Launch::Param(0))],
    };
    assert_eq!(set.rows[1], detail);
    assert_eq!(set.rows[0].gate, literal(Value::Bool(true)));
}

/// A root resource over `rename` is refused as a `PATCH`; the seed is the row a derivation
/// that read no method would hold.
#[test]
fn a_patch_derives_no_row_and_the_seed_is_refused() {
    let plan = notes(|b, _| {
        let id = b.constant(&Value::str("7"));
        let string = b.primitive(TypeKind::String);
        b.resource("renamed", "rename", &[id], string, None);
    });
    let mut set = Set::derive(&plan);
    let refused = [("renamed", "not a GET")];
    holds(&set, &["list", "detail"], &refused).unwrap();
    let mut row = set.rows[1].clone();
    (row.resource, row.method) = ("renamed".into(), "PATCH".into());
    set.rows.push(row);
    set.refused.clear();
    let why = holds(&set, &["list", "detail"], &refused).unwrap_err();
    assert!(why.contains("renamed"), "{why}");
}

/// A gate over state derives no row; the seed is the row a derivation that ignored its gate
/// would hold.
#[test]
fn a_state_gate_derives_no_row_and_the_seed_is_refused() {
    let plan = notes(|b, _| {
        let boolean = b.primitive(TypeKind::Bool);
        let init = b.constant(&Value::Bool(false));
        let flag = b.slot("flag", boolean, init);
        let source = b.source("flagged", &[], boolean);
        b.fetch(
            source,
            "GET",
            "https://x.example/f",
            "https://x.example",
            &[],
            &[],
            "",
            "",
            "",
        );
        let r = b.resource("flagged", "flagged", &[], boolean, None);
        let mut a = Asm::new();
        a.load_slot(flag);
        let gate = b.code(a);
        b.set_resource_gate(r, gate);
    });
    let mut set = Set::derive(&plan);
    let refused = [("flagged", "reads state")];
    holds(&set, &["list", "detail"], &refused).unwrap();
    let mut row = set.rows[0].clone();
    row.resource = "flagged".into();
    set.rows.push(row);
    set.refused.clear();
    assert!(holds(&set, &["list", "detail"], &refused).is_err());
}

/// Each refused resource's reason and the gate it keeps.
fn kept(set: &Set) -> Vec<(&str, &str, Option<&Launch>)> {
    (set.refused.iter())
        .map(|(n, why, gate)| (n.as_str(), *why, gate.as_ref()))
        .collect()
}

/// A resource refused for its argument, for its method or for a source another resource asks
/// keeps the gate it was read with, so a host can tell a route where it is never asked; one
/// refused for its gate keeps none. The seed is the set a derivation that dropped a decided
/// gate would hold.
#[test]
fn a_refused_resource_keeps_a_gate_it_decided() {
    let plan = notes(|b, nav| {
        let string = b.primitive(TypeKind::String);
        let init = b.constant(&Value::str(""));
        let pick = b.slot("pick", string, init);
        let (state, at_note) = (Asm::new(), Asm::new());
        let mut a = state;
        a.load_slot(pick);
        let state = b.code(a);
        let mut a = at_note;
        let note = b.str("note");
        a.load_slot(nav).call(Stdlib::Top).field(1).str(note);
        a.simple(Opcode::Eq);
        let at_note = b.code(a);
        let origin = "https://x.example";
        for name in ["picked", "flagged"] {
            let source = b.source(name, &[string], string);
            let url = format!("{origin}/{name}/{{p}}");
            b.fetch(source, "GET", &url, origin, &["p"], &[], "", "", "");
        }
        let gated = [
            ("picked", "picked", state, at_note),
            ("renamed", "rename", state, at_note),
            ("shared", "allNotes", state, at_note),
            ("flagged", "flagged", state, state),
        ];
        for (name, source, arg, gate) in gated {
            let r = b.resource(name, source, &[arg], string, None);
            b.set_resource_gate(r, gate);
        }
    });
    let note = Launch::Eq(Box::new(Launch::RouteName), Box::new(text("note")));
    let shared = "another resource asks its source";
    let expected = [
        ("list", shared, Some(&literal(Value::Bool(true)))),
        ("picked", "reads state", Some(&note)),
        ("renamed", "not a GET", Some(&note)),
        ("shared", shared, Some(&note)),
        ("flagged", "reads state", None),
    ];
    let mut set = Set::derive(&plan);
    assert_eq!(kept(&set), expected);
    set.refused[1].2 = None;
    assert_ne!(kept(&set), expected, "the seed: a dropped gate");
}

/// A refused resource's gate is read within the 256-node bound of a row: past it, it keeps
/// none, and its nodes are charged up to the first past. The seed is a kept gate past it.
#[test]
fn a_refused_resource_keeps_no_gate_past_the_bound() {
    let within = |set: &Set| {
        (set.refused.iter())
            .flat_map(|(_, _, gate)| gate)
            .all(|gate| size(gate) <= 256 && size(gate) <= set.visits[2])
    };
    // 3 + 3 * 85 = 258 nodes, over: none kept, counted to the step past (a `!=` makes two).
    let set = Set::derive(&chain("PATCH", 0, 85));
    assert_eq!(kept(&set), [("r", "not a GET", None)], "{:?}", set.visits);
    assert_eq!(set.visits[2], 258);
    // 4 + 3 * 84 = 256 nodes, at the bound: kept, and charged.
    let mut set = Set::derive(&chain("PATCH", 1, 84));
    assert_eq!(set.visits[2], 256);
    assert!(within(&set));
    let gate = set.refused[0].2.take().unwrap();
    assert_eq!(size(&gate), 256);
    set.refused[0].2 = Some(Launch::Not(Box::new(gate)));
    assert!(!within(&set), "the seed: a kept gate past the bound");
}

/// The row a declared `else source(args)` compiles to is asked only while nothing answers its
/// resource: it derives no row.
#[test]
fn a_placeholder_row_derives_no_row() {
    let plan = notes(|b, _| {
        let string = b.primitive(TypeKind::String);
        let shown = b.resource("shown", "allNotes", &[], string, None);
        let placeholder = b.resource("shown#else", "oneNote", &[], string, None);
        b.set_resource_placeholder(shown, placeholder);
    });
    let refused = [
        ("list", "another resource asks its source"),
        ("shown", "another resource asks its source"),
        ("detail", "another resource asks its source"),
        ("shown#else", "not a root resource"),
    ];
    let mut set = Set::derive(&plan);
    set.refused.sort_by_key(|(n, w, _)| (n.clone(), *w));
    let mut expected = refused.to_vec();
    expected.sort();
    holds(&set, &[], &expected).unwrap();
}

/// A `GET` with a body is refused by name (the compiler refuses one at the source).
#[test]
fn a_get_with_a_body_derives_no_row() {
    let plan = notes(|b, _| {
        let string = b.primitive(TypeKind::String);
        let source = b.source("bodied", &[], string);
        b.fetch(
            source,
            "GET",
            "https://x.example/b",
            "https://x.example",
            &[],
            &[],
            "json",
            "",
            "",
        );
        b.resource("bodied", "bodied", &[], string, None);
    });
    let set = Set::derive(&plan);
    holds(&set, &["list", "detail"], &[("bodied", "sends a body")]).unwrap();
}

/// A plan of `n` independent root `GET`s.
fn flat(n: usize) -> Plan {
    let mut b = PlanBuilder::new(0, 1);
    let string = b.primitive(TypeKind::String);
    for i in 0..n {
        let name = format!("r{i}");
        let source = b.source(&name, &[], string);
        let url = format!("https://x.example/{i}");
        b.fetch(
            source,
            "GET",
            &url,
            "https://x.example",
            &[],
            &[],
            "",
            "",
            "",
        );
        b.resource(&name, &name, &[], string, None);
    }
    b.finish().unwrap()
}

/// Nine rows derive none; the seed is the nine a derivation without the cap would hold.
#[test]
fn nine_rows_derive_none_and_the_seed_is_refused() {
    let names: Vec<String> = (0..9).map(|i| format!("r{i}")).collect();
    let over: Vec<_> = names
        .iter()
        .map(|n| (n.as_str(), "over the launch set's cap"))
        .collect();
    let mut set = Set::derive(&flat(9));
    holds(&set, &[], &over).unwrap();
    holds(
        &Set::derive(&flat(LAUNCH_ROWS)),
        &names[..8].iter().map(String::as_str).collect::<Vec<_>>(),
        &[],
    )
    .unwrap();
    set.rows = (0..9).flat_map(|_| Set::derive(&flat(1)).rows).collect();
    set.refused.clear();
    assert!(holds(&set, &[], &over).is_err());
}

/// The cost law, per kind of read: each resource is visited once; each declared source's
/// name and each Forma token's name are read once; each header is read at most once, and
/// only for a source one root resource asks; a resource's gate and arguments read at most
/// 1,024 instructions and build at most 512 term nodes (it is refused at the first past 256,
/// and one step copies at most a term already counted) holding at most 8,192 bytes of text
/// (refused at the first past 4,096, a step copying at most a literal of 4,096 or a term
/// already counted), beside the text of the headers of the source it alone asks, charged
/// once; at most [`LAUNCH_ROWS`] rows are built.
fn bound(plan: &Plan) -> [u32; 8] {
    let headers = plan.fetches.iter().map(|f| f.headers.len).sum();
    let parts = (plan.fetches.iter()).flat_map(|f| plan.fetch_parts(f.headers));
    let text: usize = parts.map(|(n, v)| n.len() + v.len()).sum();
    let (r, f) = (plan.resources.len() as u32, plan.fetches.len() as u32);
    let rows = r.min(LAUNCH_ROWS as u32);
    [
        r,
        1024 * r,
        512 * r,
        f,
        headers,
        plan.theme.len() as u32,
        rows,
        8192 * r + text as u32,
    ]
}

/// The check: at 1 and at 8 (eightfold apart) every count is within the law's bound, with
/// time beside the counts.
fn lawful(derive: fn(&Plan) -> Set, plan: fn(usize) -> Plan) -> Result<(), String> {
    let mut over = Vec::new();
    for n in [1, 8] {
        let plan = plan(n);
        let start = std::time::Instant::now();
        let set = derive(&plan);
        let us = start.elapsed().as_micros();
        let v = set.visits;
        println!(
            "LAUNCH_SET_WORK=n:{n}, resources:{}, instructions:{}, nodes:{}, sources:{}, headers:{}, tokens:{}, rows:{}, text:{}, us:{us}",
            v[0], v[1], v[2], v[3], v[4], v[5], v[6], v[7]
        );
        let bound = bound(&plan);
        over.extend(
            [0, 1, 2, 3, 4, 5, 7]
                .into_iter()
                .filter(|&k| v[k] > bound[k])
                .map(|k| (n, k, v[k], bound[k])),
        );
    }
    match over.is_empty() {
        true => Ok(()),
        false => Err(format!("(n, count, read, bound) over: {over:?}")),
    }
}

/// Every count at `n` rows is `n` times its count at one.
fn linear(plan: fn(usize) -> Plan) -> Result<(), String> {
    linear_by(Set::derive, plan)
}

fn linear_by(derive: fn(&Plan) -> Set, plan: fn(usize) -> Plan) -> Result<(), String> {
    let (one, eight) = (derive(&plan(1)), derive(&plan(8)));
    match (one.rows.len(), eight.rows.len()) {
        (1, 8) if eight.visits == one.visits.map(|c| 8 * c) => Ok(()),
        _ => Err(format!("at 1: {:?}, at 8: {:?}", one.visits, eight.visits)),
    }
}

/// [`flat`], each resource gated as Notes' detail is, on the route name, and asking with a
/// path parameter.
fn flat_gated(n: usize) -> Plan {
    gated_rows(n, false)
}

/// [`flat_gated`], and beside each row a `PATCH` with its gate and argument, which the set
/// refuses keeping the gate.
fn flat_refused(n: usize) -> Plan {
    gated_rows(n, true)
}

fn gated_rows(n: usize, patched: bool) -> Plan {
    let mut b = PlanBuilder::new(0, 1);
    let string = b.primitive(TypeKind::String);
    let unit = b.constant(&Value::Unit);
    let router = b.record("Router", &[("tab", string)]);
    let nav = b.slot("nav", router, unit);
    b.set_router(nav);
    b.route("note", "/notes/:id", None, false, false);
    let note = b.str("note");
    for i in 0..n {
        let name = format!("g{i}");
        let source = b.source(&name, &[string], string);
        let url = format!("https://x.example/{i}/{{id}}");
        b.fetch(
            source,
            "GET",
            &url,
            "https://x.example",
            &["id"],
            &[],
            "",
            "",
            "",
        );
        let mut a = Asm::new();
        a.load_slot(nav).call(Stdlib::Top).field(4).field(0);
        let arg = b.code(a);
        let r = b.resource(&name, &name, &[arg], string, None);
        let mut a = Asm::new();
        a.load_slot(nav)
            .call(Stdlib::Top)
            .field(1)
            .str(note)
            .simple(Opcode::Eq);
        let gate = b.code(a);
        b.set_resource_gate(r, gate);
        if patched {
            let name = format!("p{i}");
            let source = b.source(&name, &[string], string);
            let url = format!("https://x.example/{i}/{{id}}");
            let origin = "https://x.example";
            b.fetch(source, "PATCH", &url, origin, &["id"], &[], "json", "", "");
            let r = b.resource(&name, &name, &[arg], string, None);
            b.set_resource_gate(r, gate);
        }
    }
    b.finish().unwrap()
}

/// [`flat_gated`], each resource gated on a query parameter, `searchParam(top(nav), "q") !=
/// "mute"`, and asking with a branch on the route name between a path and a query parameter.
fn flat_queried(n: usize) -> Plan {
    let mut b = PlanBuilder::new(0, 1);
    let string = b.primitive(TypeKind::String);
    let unit = b.constant(&Value::Unit);
    let router = b.record("Router", &[("tab", string)]);
    let nav = b.slot("nav", router, unit);
    b.set_router(nav);
    b.route("note", "/notes/:id", None, false, false);
    let (note, q, mute) = (b.str("note"), b.str("q"), b.str("mute"));
    for i in 0..n {
        let name = format!("q{i}");
        let source = b.source(&name, &[string], string);
        let (url, origin) = (format!("https://x.example/{i}/{{id}}"), "https://x.example");
        b.fetch(source, "GET", &url, origin, &["id"], &[], "", "", "");
        let mut a = Asm::new();
        let (no, end) = (a.label(), a.label());
        a.load_slot(nav).call(Stdlib::Top).field(1).str(note);
        a.simple(Opcode::Eq).jump_if_false(no);
        a.load_slot(nav).call(Stdlib::Top).field(4).field(0);
        a.jump(end).place(no);
        a.load_slot(nav)
            .call(Stdlib::Top)
            .str(q)
            .call(Stdlib::SearchParam);
        a.place(end);
        let arg = b.code(a);
        let r = b.resource(&name, &name, &[arg], string, None);
        let mut a = Asm::new();
        a.load_slot(nav)
            .call(Stdlib::Top)
            .str(q)
            .call(Stdlib::SearchParam);
        a.str(mute).simple(Opcode::Ne);
        let gate = b.code(a);
        b.set_resource_gate(r, gate);
    }
    b.finish().unwrap()
}

/// `n` root resources over one source that declares `n` static headers.
fn shared(n: usize) -> Plan {
    let mut b = PlanBuilder::new(0, 1);
    let string = b.primitive(TypeKind::String);
    let source = b.source("s", &[], string);
    let headers: Vec<_> = (0..n)
        .map(|i| (format!("X-{i}"), "v".to_string()))
        .collect();
    let headers: Vec<_> = (headers.iter())
        .map(|(k, v)| (k.as_str(), v.as_str()))
        .collect();
    let origin = "https://x.example";
    b.fetch(source, "GET", origin, origin, &[], &headers, "", "", "");
    for i in 0..n {
        b.resource(&format!("r{i}"), "s", &[], string, None);
    }
    b.finish().unwrap()
}

/// `n` root resources, each asking with one string argument, and `n` Forma tokens.
fn tokened(n: usize) -> Plan {
    let mut b = PlanBuilder::new(0, 1);
    let string = b.primitive(TypeKind::String);
    for i in 0..n {
        b.theme_entry(&format!("tok{i}"), "", "#000000");
        let name = format!("t{i}");
        let source = b.source(&name, &[string], string);
        let (url, origin) = (format!("https://x.example/{i}/{{s}}"), "https://x.example");
        b.fetch(source, "GET", &url, origin, &["s"], &[], "", "", "");
        let mut a = Asm::new();
        a.str(b.str(&format!("x{i}")));
        let arg = b.code(a);
        b.resource(&name, &name, &[arg], string, None);
    }
    b.finish().unwrap()
}

/// The derivation with one of its indexes removed: a source found by a scan of the declared
/// sources from the first, a source's headers read as it is found (before the shared-source
/// refusal), or a token told by a scan of the theme.
struct Unindexed<'p>(Index<'p>, [bool; 3]);

impl<'p> Lookup<'p> for Unindexed<'p> {
    fn source(&mut self, reads: &mut Reads<'p>, name: &str) -> Option<&'p FetchesRow> {
        let found = match self.1[0] {
            true => reads.plan.fetches.iter().find(|f| reads.source(f) == name),
            false => self.0.source(reads, name),
        };
        if let (Some(f), true) = (found, self.1[1]) {
            reads.headers(f);
        }
        found
    }

    fn token(&mut self, reads: &mut Reads<'p>, s: StrId) -> bool {
        match self.1[2] {
            true => reads.plan.theme.iter().any(|t| reads.token(t) == s),
            false => self.0.token(reads, s),
        }
    }
}

fn unindexed(seed: [bool; 3]) -> impl Fn(&Plan) -> Set {
    move |plan| Set::derive_by(plan, |reads| Unindexed(Index::new(reads), seed))
}

#[test]
fn deriving_is_within_its_law_and_each_unindexed_seed_is_refused() {
    // Each selection: gated on the route with a parameter argument; the same beside as many
    // refused resources, each keeping its gate; gated on a query parameter with a branch
    // argument; ungated with none on a plan with no router; one source asked by every
    // resource; string arguments and tokens; every resource gated on one 4,096-byte literal.
    for plan in [
        flat_gated,
        flat_refused,
        flat_queried,
        flat,
        shared,
        tokened,
        |n| one_literal(n, 4096),
        |n| one_literal(n, 65_536),
    ] {
        lawful(Set::derive, plan).unwrap();
    }
    for plan in [flat_gated, flat_refused, flat_queried, flat, tokened] {
        linear(plan).unwrap();
    }
    let set = Set::derive(&flat_refused(8));
    assert!(set
        .refused
        .iter()
        .all(|(_, why, gate)| *why == "not a GET" && gate.is_some()));
    // The seed: each refused resource's gate read again for every refused resource, which
    // stays under the bound at 8 and is refused as a ratio.
    let again = |plan: &Plan| {
        let mut set = Set::derive(plan);
        for _ in 0..set.refused.len() {
            set.visits[1] += Set::derive(plan).visits[1] / 2;
        }
        set
    };
    lawful(again, flat_refused).unwrap();
    assert!(linear_by(again, flat_refused).is_err());
    // Text: each gate's literal, "note", at 1 and at 8 rows, each beside a refused resource.
    assert_eq!(
        [1, 8].map(|n| Set::derive(&flat_refused(n)).visits[7]),
        [8, 64]
    );
    // The seed: each refused resource's text copied again for every refused resource.
    let copies = |plan: &Plan| {
        let mut set = Set::derive(plan);
        for _ in 0..set.refused.len() {
            set.visits[7] += Set::derive(plan).visits[7] / 2;
        }
        set
    };
    assert!(linear_by(copies, flat_refused).is_err());
    // Each seed is refused on its own count, and on no other.
    let seeds: [(fn(&Plan) -> Set, fn(usize) -> Plan, &str); 3] = [
        (
            |p| unindexed([true, false, false])(p),
            flat,
            "[(1, 3, 2, 1), (8, 3, 44, 8)]",
        ),
        (
            |p| unindexed([false, true, false])(p),
            shared,
            "[(1, 4, 2, 1), (8, 4, 64, 8)]",
        ),
        (
            |p| unindexed([false, false, true])(p),
            tokened,
            "[(1, 5, 2, 1), (8, 5, 72, 8)]",
        ),
    ];
    for (seed, plan, over) in seeds {
        let why = lawful(seed, plan).unwrap_err();
        assert!(why.ends_with(over), "{why}");
    }
    // The seed: a pass over every resource for each row, refused as a ratio.
    let quadratic = |plan: &Plan| {
        let mut set = Set::derive(plan);
        for _ in 0..set.rows.len() {
            set.visits[0] += Set::derive(plan).visits[0];
        }
        set
    };
    let why = lawful(quadratic, flat_gated).unwrap_err();
    assert!(why.ends_with("[(1, 0, 2, 1), (8, 0, 72, 8)]"), "{why}");
}

/// A plan whose one root `GET` is gated on the code `gate` writes, given the router slot.
fn gated(gate: impl FnOnce(&mut Asm, &mut PlanBuilder, SlotsId)) -> Plan {
    gated_by("GET", gate)
}

/// [`gated`], its source asked by `method`.
fn gated_by(method: &str, gate: impl FnOnce(&mut Asm, &mut PlanBuilder, SlotsId)) -> Plan {
    gated_asking(method, false, gate)
}

/// [`gated_by`], its source asked with a state slot when `stated`, which refuses it for its
/// argument after its gate is read.
fn gated_asking(
    method: &str,
    stated: bool,
    gate: impl FnOnce(&mut Asm, &mut PlanBuilder, SlotsId),
) -> Plan {
    let mut b = PlanBuilder::new(0, 1);
    let string = b.primitive(TypeKind::String);
    let unit = b.constant(&Value::Unit);
    let router = b.record("Router", &[("tab", string)]);
    let nav = b.slot("nav", router, unit);
    b.set_router(nav);
    b.route("home", "/", None, false, false);
    let mut a = Asm::new();
    gate(&mut a, &mut b, nav);
    let gate = b.code(a);
    let (params, origin) = (&["p"][..usize::from(stated)], "https://x.example");
    let source = b.source("s", &vec![string; params.len()], string);
    b.fetch(source, method, origin, origin, params, &[], "", "", "");
    let init = b.constant(&Value::str(""));
    let pick = b.slot("pick", string, init);
    let mut a = Asm::new();
    a.load_slot(pick);
    let arg = b.code(a);
    let r = b.resource("r", "s", &[arg][..params.len()], string, None);
    b.set_resource_gate(r, gate);
    b.finish().unwrap()
}

/// The nodes of `t`.
fn size(t: &Launch) -> u32 {
    1 + match t {
        Launch::Eq(a, b) => size(a) + size(b),
        Launch::Not(a) => size(a),
        Launch::If(c, a, b) => size(c) + size(a) + size(b),
        _ => 0,
    }
}

/// `top(nav).name == "home"`, negated `nots` times, then `!= false` `n` times,
/// left-associative.
fn chain(method: &str, nots: usize, n: usize) -> Plan {
    chain_asking(method, false, nots, n)
}

/// [`chain`] as [`gated_asking`] asks it.
fn chain_asking(method: &str, stated: bool, nots: usize, n: usize) -> Plan {
    gated_asking(method, stated, |a, b, nav| {
        let home = b.str("home");
        a.load_slot(nav).call(Stdlib::Top).field(1).str(home);
        a.simple(Opcode::Eq);
        for _ in 0..nots {
            a.simple(Opcode::Not);
        }
        for _ in 0..n {
            a.bool(false).simple(Opcode::Ne);
        }
    })
}

#[test]
fn every_term_node_is_charged_where_it_is_made() {
    // 3 + 3 * 85 = 258 nodes, and 5 + 3 * 84 = 257, one over the bound, derive no row.
    for (nots, n) in [(0, 85), (2, 84)] {
        let set = Set::derive(&chain("GET", nots, n));
        let why = [("r".to_string(), "too large a term", None)];
        assert_eq!(set.refused, why, "{nots} {n}: {:?}", set.visits);
    }
    // 4 + 3 * 84 = 256 nodes, at the bound, derives its row, and costs its size.
    let set = Set::derive(&chain("GET", 1, 84));
    assert_eq!((size(&set.rows[0].gate), set.visits[2]), (256, 256));
    // A branch the launch URL decides costs its `If` and both ways.
    let set = Set::derive(&gated(|a, b, nav| {
        let (no, end) = (a.label(), a.label());
        for (i, s) in ["a", "b", "c"].into_iter().enumerate() {
            let s = b.str(s);
            a.load_slot(nav).call(Stdlib::Top).field(1).str(s);
            a.simple(Opcode::Eq);
            match i {
                0 => a.jump_if_false(no),
                1 => a.jump(end).place(no),
                _ => a.place(end),
            };
        }
    }));
    assert_eq!((size(&set.rows[0].gate), set.visits[2]), (10, 10));
    // A resource with no `when` is gated on `true`, one node of its row: an argument
    // `route == "item"`, `!= false` 83 times, negated `nots` times, choosing "y" or "n" is
    // 255 + `nots` nodes, and with its gate at the bound, or one over.
    let ungated = |nots| {
        asked(move |a, b, nav| {
            let (item, y, n) = (b.str("item"), b.str("y"), b.str("n"));
            let (no, end) = (a.label(), a.label());
            a.load_slot(nav).call(Stdlib::Top).field(1).str(item);
            a.simple(Opcode::Eq);
            for _ in 0..83 {
                a.bool(false).simple(Opcode::Ne);
            }
            for _ in 0..nots {
                a.simple(Opcode::Not);
            }
            a.jump_if_false(no).str(y).jump(end);
            a.place(no).str(n).place(end);
        })
    };
    let set = Set::derive(&ungated(0));
    let row = &set.rows[0];
    let sizes = size(&row.gate) + size(&row.args[0].1);
    assert_eq!((sizes, set.visits[2]), (256, 256));
    let set = Set::derive(&ungated(1));
    // Refused for its argument, it keeps its gate.
    let why = [(
        "r".to_string(),
        "too large a term",
        Some(literal(Value::Bool(true))),
    )];
    assert_eq!(set.refused, why, "{:?} {:?}", set.visits, set.rows);
}

thread_local! {
    /// The term nodes boxed on this thread: allocations of a [`Launch`]'s layout.
    static BOXED: Cell<u32> = const { Cell::new(0) };
    /// The bytes allocated on this thread and not yet freed, and the most at once since
    /// [`held`] began.
    static LIVE: Cell<[usize; 2]> = const { Cell::new([0, 0]) };
}

/// The system allocator, counting each term node it boxes and the bytes it holds.
struct Counting;

unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        if layout == Layout::new::<Launch>() {
            let _ = BOXED.try_with(|n| n.set(n.get() + 1));
        }
        let _ = LIVE.try_with(|l| {
            let [live, peak] = l.get();
            l.set([live + layout.size(), peak.max(live + layout.size())]);
        });
        unsafe { System.alloc(layout) }
    }

    unsafe fn dealloc(&self, at: *mut u8, layout: Layout) {
        let _ = LIVE.try_with(|l| {
            let [live, peak] = l.get();
            l.set([live.saturating_sub(layout.size()), peak]);
        });
        unsafe { System.dealloc(at, layout) }
    }
}

#[global_allocator]
static COUNTING: Counting = Counting;

/// The term nodes `derive` builds on `plan`, a gate with no branch being its one unboxed node
/// and every other boxed, beside `visits[2]`'s charge for them.
fn constructed(derive: impl Fn(&Plan) -> Set, plan: &Plan) -> (u32, u32) {
    let before = BOXED.with(Cell::get);
    let set = derive(plan);
    (BOXED.with(Cell::get) - before + 1, set.visits[2])
}

/// The most bytes `derive` holds at once on `plan`, and the bytes the set it returns keeps,
/// each beyond what was held before.
fn held(derive: impl Fn(&Plan) -> Set, plan: &Plan) -> [usize; 2] {
    let before = LIVE.with(|l| {
        let [live, _] = l.get();
        l.set([live, live]);
        live
    });
    let set = derive(plan);
    let [live, peak] = LIVE.with(Cell::get);
    drop(set);
    [peak - before, live - before]
}

/// A resource refused for its argument builds its gate's nodes once, each charged: at a
/// 3-node gate and at 256. The seed is the gate built again for the refusal, as a copy.
#[test]
fn a_gate_kept_by_an_argument_refusal_is_built_once() {
    for (nots, n, nodes) in [(0, 0, 3), (1, 84, 256)] {
        let plan = chain_asking("GET", true, nots, n);
        let set = Set::derive(&plan);
        assert_eq!(set.refused[0].1, "reads state");
        assert_eq!(set.refused[0].2.as_ref().map(size), Some(nodes));
        assert_eq!(constructed(Set::derive, &plan), (nodes, nodes));
        let copied = |plan: &Plan| {
            let set = Set::derive(plan);
            drop(set.refused[0].2.clone());
            set
        };
        let (built, charged) = constructed(copied, &plan);
        assert!(built > charged, "the seed: a copy of the kept gate");
    }
}

const LONG: &str = "a literal too long to read at launch";

/// `top(nav).name == L`, `L` being `len` bytes.
fn named(len: usize) -> impl FnOnce(&mut Asm, &mut PlanBuilder, SlotsId) {
    move |a, b, nav| {
        let long = b.str(&"x".repeat(len));
        a.load_slot(nav).call(Stdlib::Top).field(1).str(long);
        a.simple(Opcode::Eq);
    }
}

/// `n` resources of one source, each gated on one root derive, [`named`] at `len` bytes.
fn one_literal(n: usize, len: usize) -> Plan {
    let mut b = PlanBuilder::new(0, 1);
    let (string, boolean) = (b.primitive(TypeKind::String), b.primitive(TypeKind::Bool));
    let unit = b.constant(&Value::Unit);
    let router = b.record("Router", &[("tab", string)]);
    let nav = b.slot("nav", router, unit);
    b.set_router(nav);
    b.route("home", "/", None, false, false);
    let mut a = Asm::new();
    named(len)(&mut a, &mut b, nav);
    let body = b.code(a);
    let derive = b.derive("named", boolean, body);
    let mut a = Asm::new();
    a.load_derive(derive);
    let gate = b.code(a);
    let source = b.source("s", &[], string);
    let origin = "https://x.example";
    b.fetch(source, "GET", origin, origin, &[], &[], "", "", "");
    for i in 0..n {
        let r = b.resource(&format!("r{i}"), "s", &[], string, None);
        b.set_resource_gate(r, gate);
    }
    b.finish().unwrap()
}

/// The check: the terms `set` keeps, its rows' and its refusals', and its rows' headers hold
/// at most 4,096 bytes of text a resource, beside the `Accept` a row without one is given.
fn within_text(set: &Set) -> Result<(), usize> {
    fn text(t: &Launch) -> usize {
        match t {
            Launch::Literal(v) => v.as_str().map_or(0, str::len),
            Launch::Query(q) => q.len(),
            Launch::Eq(a, b) => text(a) + text(b),
            Launch::Not(a) => text(a),
            Launch::If(c, a, b) => text(c) + text(a) + text(b),
            _ => 0,
        }
    }
    let rows =
        (set.rows.iter()).flat_map(|r| [&r.gate].into_iter().chain(r.args.iter().map(|a| &a.1)));
    let headers = (set.rows.iter()).flat_map(|r| r.headers.iter().map(|(n, v)| n.len() + v.len()));
    let kept: usize = rows
        .chain(set.refused.iter().flat_map(|r| &r.2))
        .map(text)
        .chain(headers)
        .sum();
    let accept = "Acceptapplication/json".len();
    match kept <= 4096 * (set.rows.len() + set.refused.len()) + accept * set.rows.len() {
        true => Ok(()),
        false => Err(kept),
    }
}

/// A resource's gate and arguments copy at most 4,096 bytes of literal text: past it, one
/// that would be a row is refused by name, and one refused for another reason keeps no gate;
/// so a set keeps at most 4,096 bytes of text a resource, however many share one literal.
/// The seed is the set that keeps the shared 64 KiB literal for each of 1,024 resources.
#[test]
fn a_literal_too_long_to_read_at_launch_is_not_kept() {
    let set = Set::derive(&gated(named(4096)));
    holds(&set, &["r"], &[]).unwrap();
    let set = Set::derive(&gated(named(4097)));
    assert_eq!(kept(&set), [("r", LONG, None)]);
    let set = Set::derive(&gated_by("PATCH", named(4096)));
    assert_eq!(kept(&set)[0].2.map(size), Some(3));
    let set = Set::derive(&gated_by("PATCH", named(4097)));
    assert_eq!(kept(&set), [("r", "not a GET", None)]);
    // An argument past it refuses the row, which keeps the gate it read within it.
    let set = Set::derive(&asked(|a, b, _| {
        let long = b.str(&"y".repeat(4097));
        a.str(long);
    }));
    assert_eq!(kept(&set), [("r", LONG, Some(&literal(Value::Bool(true))))]);
    // A query parameter's name is charged as the literal the query takes and as the branch's
    // copy of the local holding it, whose one read keeps it: `2 * len` and "item" and "y".
    let copied = |len| {
        asked(move |a, b, nav| {
            let (q, item, y) = (b.str(&"q".repeat(len)), b.str("item"), b.str("y"));
            let (no, end) = (a.label(), a.label());
            a.load_slot(nav)
                .call(Stdlib::Top)
                .str(q)
                .call(Stdlib::SearchParam);
            a.bind_local()
                .load_slot(nav)
                .call(Stdlib::Top)
                .field(1)
                .str(item);
            a.simple(Opcode::Eq)
                .jump_if_false(no)
                .load_local(0)
                .jump(end);
            a.place(no).str(y).place(end).drop_local();
        })
    };
    let set = Set::derive(&copied(2045));
    assert_eq!((set.rows.len(), set.visits[7]), (1, 2 * 2045 + 5));
    let set = Set::derive(&copied(2046));
    assert_eq!(kept(&set), [("r", LONG, Some(&literal(Value::Bool(true))))]);
    let shared = "another resource asks its source";
    for (len, gate) in [(64, Some(3)), (65_536, None)] {
        let set = Set::derive(&one_literal(1024, len));
        let gates: Vec<_> = (set.refused.iter())
            .map(|(_, why, gate)| (*why, gate.as_ref().map(size)))
            .collect();
        assert_eq!(gates, vec![(shared, gate); 1024], "{len}");
        assert_eq!(within_text(&set), Ok(()));
    }
    let mut set = Set::derive(&one_literal(1024, 65_536));
    let long = Launch::Eq(
        Box::new(Launch::RouteName),
        Box::new(text(&"x".repeat(65_536))),
    );
    set.refused
        .iter_mut()
        .for_each(|r| r.2 = Some(long.clone()));
    assert_eq!(
        within_text(&set),
        Err(1024 * 65_536),
        "the seed: a long literal kept"
    );
}

/// 1,024 ungated root resources over distinct sources sharing one 64 KiB literal URL derive
/// no row, and no row is built past the cap.
#[test]
fn a_set_over_its_cap_stops_at_the_ninth_row() {
    let url = format!("https://x.example/{}", "u".repeat(65_536));
    let mut b = PlanBuilder::new(0, 1);
    let string = b.primitive(TypeKind::String);
    for i in 0..1024 {
        let name = format!("r{i}");
        let source = b.source(&name, &[], string);
        b.fetch(
            source,
            "GET",
            &url,
            "https://x.example",
            &[],
            &[],
            "",
            "",
            "",
        );
        b.resource(&name, &name, &[], string, None);
    }
    let set = Set::derive(&b.finish().unwrap());
    let over = set
        .refused
        .iter()
        .filter(|(_, why, gate)| *why == "over the launch set's cap" && gate.is_some());
    assert_eq!((set.rows.len(), over.count()), (0, 1024));
    assert_eq!(set.visits[6], LAUNCH_ROWS as u32, "{:?}", set.visits);
}

/// A query parameter in a gate and a branch on the route name in an argument derive a row,
/// each term as the launch URL decides it.
#[test]
fn a_query_parameter_and_a_branch_argument_derive_a_row() {
    let set = Set::derive(&flat_queried(1));
    holds(&set, &["q0"], &[]).unwrap();
    let eq = |a, b| Box::new(Launch::Eq(Box::new(a), Box::new(b)));
    let query = || Launch::Query("q".into());
    assert_eq!(set.rows[0].gate, Launch::Not(eq(query(), text("mute"))));
    let way = Launch::If(
        eq(Launch::RouteName, text("note")),
        Box::new(Launch::Param(0)),
        Box::new(query()),
    );
    assert_eq!(set.rows[0].args, [("id".to_string(), way)]);
}

/// A plan whose one root `GET` asks `s(x)` with the code `arg` writes, given the router slot.
fn asked(arg: impl FnOnce(&mut Asm, &mut PlanBuilder, SlotsId)) -> Plan {
    let mut b = PlanBuilder::new(0, 1);
    let string = b.primitive(TypeKind::String);
    let unit = b.constant(&Value::Unit);
    let router = b.record("Router", &[("tab", string)]);
    let nav = b.slot("nav", router, unit);
    b.set_router(nav);
    b.route("item", "/items/:id", None, false, false);
    let mut a = Asm::new();
    arg(&mut a, &mut b, nav);
    let arg = b.code(a);
    let source = b.source("s", &[string], string);
    let (url, origin) = ("https://x.example/{x}", "https://x.example");
    b.fetch(source, "GET", url, origin, &["x"], &[], "", "", "");
    b.resource("r", "s", &[arg], string, None);
    b.finish().unwrap()
}

/// A query parameter named by anything but a literal, or read from anything but the top
/// entry, and a branch whose ways are of two kinds derive no row, by name. Each seed is the
/// row a derivation without that refusal would hold.
#[test]
fn a_query_read_otherwise_and_a_branch_of_two_kinds_derive_no_row() {
    let unnamed = asked(|a, _, nav| {
        a.load_slot(nav).call(Stdlib::Top);
        a.load_slot(nav).call(Stdlib::Top).field(1);
        a.call(Stdlib::SearchParam);
    });
    let off_entry = asked(|a, b, _| {
        let (x, q) = (b.str("x"), b.str("q"));
        a.str(x).str(q).call(Stdlib::SearchParam);
    });
    let kinds = asked(|a, b, nav| {
        let item = b.str("item");
        let (no, end) = (a.label(), a.label());
        a.load_slot(nav).call(Stdlib::Top).field(1).str(item);
        a.simple(Opcode::Eq)
            .jump_if_false(no)
            .number(7.0)
            .jump(end)
            .place(no);
        a.load_slot(nav)
            .call(Stdlib::Top)
            .field(4)
            .field(0)
            .place(end);
    });
    let named = "a query parameter not named by a literal";
    let two = "a branch whose ways are of two kinds";
    for (plan, why, seed) in [
        (unnamed, named, Launch::Query("item".into())),
        (off_entry, named, Launch::Query("q".into())),
        (kinds, two, Launch::Param(0)),
    ] {
        let mut set = Set::derive(&plan);
        holds(&set, &[], &[("r", why)]).unwrap();
        let mut row = Set::derive(&flat_queried(1)).rows.remove(0);
        (row.resource, row.args[0].1) = ("r".into(), seed);
        set.rows.push(row);
        assert!(holds(&set, &[], &[("r", why)]).is_err());
    }
}

/// `top(nav)`'s query parameter named by `len` bytes, read in an argument, or compared with
/// `""` in a gate when `gate`.
fn queried(len: usize, gate: bool) -> impl FnOnce(&mut Asm, &mut PlanBuilder, SlotsId) {
    move |a, b, nav| {
        let (q, empty) = (b.str(&"q".repeat(len)), b.str(""));
        a.load_slot(nav)
            .call(Stdlib::Top)
            .str(q)
            .call(Stdlib::SearchParam);
        if gate {
            a.str(empty).simple(Opcode::Eq);
        }
    }
}

/// A literal of `len` bytes through `fn id(x) = x`, as the compiler expands it: the argument
/// bound as a local, read, and dropped.
fn identity(len: usize) -> impl FnOnce(&mut Asm, &mut PlanBuilder, SlotsId) {
    move |a, b, _| {
        let long = b.str(&"y".repeat(len));
        a.str(long).bind_local().load_local(0).drop_local();
    }
}

/// A term's text is charged by what the kept term holds: a query parameter's name once, not
/// again as the query it becomes, and a literal through a function that returns it once, not
/// again as the local's read. 4,096 bytes of either is a row, and a gate comparing the query
/// with `""` is kept by a `PATCH`; 4,097 is not. The seed is the set a derivation charging
/// each twice holds at 2,049: the one this derivation holds at 4,097.
#[test]
fn a_term_is_charged_the_text_it_holds() {
    let refused = [("r", LONG, Some(&literal(Value::Bool(true))))];
    for len in [2049, 4096, 4097] {
        for plan in [asked(queried(len, false)), asked(identity(len))] {
            let set = Set::derive(&plan);
            match len {
                4097 => assert_eq!(kept(&set), refused, "{len}"),
                _ => holds(&set, &["r"], &[]).unwrap(),
            }
        }
        let set = Set::derive(&gated_by("PATCH", queried(len, true)));
        let gate = kept(&set)[0].2.map(size);
        assert_eq!(gate, (len < 4097).then_some(3), "{len}");
    }
    let seed = Set::derive(&asked(queried(4097, false)));
    assert!(holds(&seed, &["r"], &[]).is_err(), "the seed");
}

/// `n` headers `X-<i>` sharing one interned value of `len` bytes, on the source the one
/// ungated root resource asks.
fn headed(n: usize, len: usize) -> Plan {
    let mut b = PlanBuilder::new(0, 1);
    let string = b.primitive(TypeKind::String);
    let source = b.source("s", &[], string);
    let (value, names) = ("v".repeat(len), (0..n).map(|i| format!("X-{i}")));
    let names: Vec<_> = names.collect();
    let headers: Vec<_> = (names.iter())
        .map(|k| (k.as_str(), value.as_str()))
        .collect();
    let origin = "https://x.example";
    b.fetch(source, "GET", origin, origin, &[], &headers, "", "", "");
    b.resource("r", "s", &[], string, None);
    b.finish().unwrap()
}

/// A row copies its source's headers, so their names and values are text of the row: one
/// header of 4,096 bytes in all is a row, one more byte is refused by name, and the set keeps
/// at most 4,096 bytes of text a resource however many headers share one value. The table
/// is the plan's bytes against the bytes the set keeps. The seed is the row that keeps 128
/// headers of 4 KiB.
#[test]
fn a_sources_headers_are_text_of_its_row() {
    for (n, len) in [1, 16, 128]
        .into_iter()
        .flat_map(|n| [64, 1024, 4096].map(|l| (n, l)))
    {
        let plan = headed(n, len);
        let [peak, kept] = held(Set::derive, &plan);
        let set = Set::derive(&plan);
        println!(
            "LAUNCH_SET_HEADERS=headers:{n}, value:{len}, plan:{}, kept:{kept}, peak:{peak}, rows:{}",
            plan.encode().len(),
            set.rows.len()
        );
        assert_eq!(within_text(&set), Ok(()), "{n} {len}");
    }
    holds(&Set::derive(&headed(1, 4093)), &["r"], &[]).unwrap();
    let set = Set::derive(&headed(1, 4094));
    assert_eq!(kept(&set), [("r", LONG, Some(&literal(Value::Bool(true))))]);
    let mut seed = Set::derive(&headed(1, 64));
    seed.rows[0].headers = (0..128)
        .map(|i| (format!("X-{i}"), "v".repeat(4096)))
        .collect();
    assert!(within_text(&seed).is_err(), "the seed");
}

/// A literal past 4,096 bytes is refused before it is copied: the most deriving holds at once
/// is the same at 4,097 bytes and at 64 KiB, and under 4,097, in a gate, an argument, a query
/// parameter's name and a function's argument. The seed copies the literal first.
#[test]
fn an_over_long_literal_is_refused_before_it_is_copied() {
    let plans: [fn(usize) -> Plan; 4] = [
        |len| gated(named(len)),
        |len| asked(identity(len)),
        |len| asked(queried(len, false)),
        |len| {
            asked(move |a, b, _| {
                a.str(b.str(&"z".repeat(len)));
            })
        },
    ];
    for plan in plans {
        let [peak, _] = held(Set::derive, &plan(4097));
        assert!(peak < 4097, "{peak}");
        assert_eq!(held(Set::derive, &plan(65_536))[0], peak);
    }
    let first = |plan: &Plan| {
        let copy = Value::str(&"x".repeat(4097));
        let set = Set::derive(plan);
        drop(copy);
        set
    };
    assert!(held(first, &gated(named(4097)))[0] >= 4097, "the seed");
}

/// Two root `GET`s: `pair` asked with 3,000 and 2,000 bytes of literal, `plain` with none.
fn paired(lens: [usize; 2]) -> Plan {
    let mut b = PlanBuilder::new(0, 1);
    let string = b.primitive(TypeKind::String);
    let origin = "https://x.example";
    let pair = b.source("pair", &[string, string], string);
    b.fetch(
        pair,
        "GET",
        "https://x.example/{a}/{b}",
        origin,
        &["a", "b"],
        &[],
        "",
        "",
        "",
    );
    let plain = b.source("plain", &[], string);
    b.fetch(plain, "GET", origin, origin, &[], &[], "", "", "");
    let args = lens.map(|len| {
        let mut a = Asm::new();
        a.str(b.str(&"p".repeat(len)));
        b.code(a)
    });
    b.resource("pair", "pair", &args, string, None);
    b.resource("plain", "plain", &[], string, None);
    b.finish().unwrap()
}

/// Each resource has its own 4,096 bytes: `pair`'s 5,000 are refused though the set's two
/// resources hold 5,000 in all. The seed is the set an allowance pooled across the set holds.
#[test]
fn each_resource_has_its_own_allowance_of_text() {
    let set = Set::derive(&paired([3000, 2000]));
    holds(&set, &["plain"], &[("pair", LONG)]).unwrap();
    let seed = Set::derive(&paired([2048, 2048]));
    assert!(
        holds(&seed, &["plain"], &[("pair", LONG)]).is_err(),
        "the seed"
    );
}

#[test]
fn owned_route_screen_resource_derives_launch_row_alongside_root_shell() {
    use exact_plan::{
        ActionsRange, ArgsRange, ComponentSlotFillsRange, ComponentUsesRow, DerivesRange,
        RegionKind, ResourcesRange, SlotsRange,
    };

    let mut b = PlanBuilder::new(0, 1);
    let string = b.primitive(TypeKind::String);
    let router_ty = b.record("Router", &[]);
    let unit = b.constant(&Value::Unit);
    let router = b.slot("nav", router_ty, unit);
    b.set_router(router);
    b.route("home", "/", None, false, false);
    b.route("note", "/notes/:id", None, false, false);

    let origin = "https://notes.example";
    let list_src = b.source("listNotes", &[], string);
    b.fetch(
        list_src,
        "GET",
        "https://notes.example/notes",
        origin,
        &[],
        &[],
        "",
        "",
        "",
    );
    let detail_src = b.source("getNote", &[string], string);
    b.fetch(
        detail_src,
        "GET",
        "https://notes.example/notes/{id}",
        origin,
        &["id"],
        &[],
        "",
        "",
        "",
    );

    // Root/shell resource (owner = None).
    b.resource("notes", "listNotes", &[], string, None);

    // Route-gated region: `if top(nav).name == "note" { NoteDetail(id=top(nav).params.id) }`.
    let root_node = b.node(0, None, None, 0, &[], &[], None);
    let mut cond_asm = Asm::new();
    cond_asm.load_slot(router);
    cond_asm.call(exact_plan::Stdlib::Top);
    cond_asm.field(1);
    let note_name = b.str("note");
    cond_asm.str(note_name);
    cond_asm.simple(exact_plan::Opcode::Eq);
    let cond_code = b.code(cond_asm);
    let (_, route_arms) = b.region(
        RegionKind::When,
        Some(root_node),
        None,
        0,
        cond_code,
        unit,
        2,
    );
    let note_arm = route_arms[0];

    // Component def `NoteDetail` with prop `id` and owned resource `detail = getNote(id)`.
    let (_, comp_arms) = b.region(RegionKind::When, None, None, 0, unit, unit, 2);
    let comp_arm = comp_arms[0];
    let prop_start = b.plan().derives.len() as u32;
    let id_prop = b.derive("NoteDetail::id", string, unit);
    b.set_derive_unsettled(id_prop, Some(comp_arm));
    let props = DerivesRange {
        start: prop_start,
        len: 1,
    };

    let mut arg_asm = Asm::new();
    arg_asm.load_derive(id_prop);
    let arg_code = b.code(arg_asm);
    let res_start = b.plan().resources.len() as u32;
    let detail = b.resource("detail", "getNote", &[arg_code], string, None);
    b.set_resource_owner(detail, comp_arm);

    let def_id = b.component_def("NoteDetail", comp_arm, props);
    b.set_component_def_layout(
        def_id,
        1,
        SlotsRange::default(),
        DerivesRange::default(),
        ActionsRange::default(),
        ResourcesRange {
            start: res_start,
            len: 1,
        },
        None,
        Plan::pack_span(10, 1),
    );

    let mut pass_id = Asm::new();
    pass_id.load_slot(router);
    pass_id.call(exact_plan::Stdlib::Top);
    pass_id.field(4);
    pass_id.field(0);
    let pass_id_code = b.code(pass_id);
    b.component_use(
        ComponentUsesRow {
            def: def_id,
            parent: None,
            arm: Some(note_arm),
            order: 0,
            args: ArgsRange::default(),
            slot_fill_refs: ComponentSlotFillsRange::default(),
            call_site_span: Plan::pack_span(4, 7),
        },
        &[pass_id_code],
    );

    let plan = b.finish().expect("valid plan");
    let set = Set::derive(&plan);
    holds(&set, &["notes", "detail"], &[]).unwrap();
    let detail_row = set.rows.iter().find(|r| r.resource == "detail").unwrap();
    assert_eq!(
        detail_row.gate,
        Launch::Eq(
            Box::new(Launch::RouteName),
            Box::new(Launch::Literal(Value::str("note"))),
        )
    );
    assert_eq!(detail_row.args, vec![("id".to_string(), Launch::Param(0))]);
}

use contract_lower::{lower_with_collection_port, LowerError, LoweredPlan};
use exact_plan::collection::{Admission, CollectionPlan, Operation, KEY_ASCENDING, ORIGIN};
use exact_plan::{Opcode, Plan, SlotsId, TypeKind};

const NOTES: &str = r#"shape Note
  id: string
  title: string
collection notes: Note key id origin
  order (id)
component Notes
  state draft = ""
  action typeTitle(v: string)
    draft = v
  action add
    write notes.add(Note(title=draft))
  action save(n: Note)
    write notes.put(Note(id=n.id, title=draft))
  action remove(k: string)
    write notes.remove(k)
  view
    column
      if failed(notes)
        text "Unavailable"
      list virtualized=true height=384 estimated-item-height=48
        for n in notes
          row height=48
            text n.title
"#;
const HELLO: &str = "component Hello\n  view\n    text \"Hello\"\n";
const SAVE: &str = "    write notes.put(Note(id=n.id, title=draft))\n";

fn lower(source: &str) -> Result<LoweredPlan, Vec<LowerError>> {
    let file = contract_syntax::parse(source).unwrap();
    let checked = contract_types::check(&file, contract_lower::tags::style).unwrap();
    let analysis = contract_analyze::check(&checked).unwrap();
    lower_with_collection_port(&checked, &analysis, None)
}

fn selected(source: &str) -> (CollectionPlan, Vec<u8>) {
    let LoweredPlan::Collection(plan, bytes) = lower(source).unwrap() else {
        panic!("a collection declaration must select an envelope");
    };
    let opened = CollectionPlan::decode(&bytes, Admission::Open).unwrap();
    assert_eq!(opened, plan);
    (opened, bytes)
}

#[test]
fn origin_contract_selects_only_its_descriptor() {
    let (selected_plan, bytes) = selected(NOTES);
    let plan = selected_plan.plan();
    let decl = selected_plan.declaration();
    assert_eq!(decl.name, "notes");
    assert_eq!(decl.pitch, 48.0);
    assert_eq!(decl.authority, ORIGIN);
    assert_eq!(decl.order, [KEY_ASCENDING]);
    assert_eq!(plan.str(plan.type_(decl.shape).name), "Note");
    assert_eq!(plan.str(plan.field(decl.key).name), "id");
    assert_eq!(plan.type_(plan.field(decl.key).ty).kind, TypeKind::String);
    let region = plan.region(decl.region);
    assert_eq!(region.kind, exact_plan::RegionKind::Each);
    assert_eq!(
        plan.node(
            exact_plan::PlanView::new(plan)
                .region_parent(decl.region)
                .unwrap()
        )
        .node_type,
        4
    );
    assert_eq!(
        plan.code(region.subject),
        [Opcode::List as u8, 0, 0, 0, 0, Opcode::Return as u8]
    );
    assert_eq!(
        plan.code(region.key),
        [
            Opcode::LoadItem as u8,
            0,
            0,
            Opcode::Field as u8,
            0,
            0,
            Opcode::Return as u8
        ]
    );
    let sites: Vec<_> = decl
        .sites
        .iter()
        .map(|site| {
            let action = plan.action(site.action);
            let code = plan.code(action.body);
            assert_eq!(
                &code[site.statement_offset as usize..][..2],
                [Opcode::Unit as u8, Opcode::Pop as u8]
            );
            (plan.str(action.name), site.operation)
        })
        .collect();
    assert_eq!(
        sites,
        [
            ("add", Operation::Add),
            ("save", Operation::Put),
            ("remove", Operation::Remove)
        ]
    );
    let add = &decl.sites[0];
    let put = &decl.sites[1];
    let remove = &decl.sites[2];
    assert_eq!(plan.code(add.argument)[0], Opcode::LoadSlot as u8);
    assert_eq!(plan.code(put.argument)[0], Opcode::LoadParam as u8);
    assert_eq!(
        plan.code(remove.argument),
        [Opcode::LoadParam as u8, 0, 0, Opcode::Return as u8]
    );
    let repeated = selected(NOTES).1;
    assert_eq!(bytes, repeated);
    println!(
        "Lowering fixture declarations={} bytes, ordinary body={} bytes, envelope={} bytes",
        bytes.len() - plan.encode().len() - 20,
        plan.encode().len(),
        bytes.len()
    );
}

#[test]
fn hello_uses_the_same_ordinary_bytes_with_the_port() {
    let file = contract_syntax::parse(HELLO).unwrap();
    let checked = contract_types::check(&file, contract_lower::tags::style).unwrap();
    let analysis = contract_analyze::check(&checked).unwrap();
    let old = contract_lower::lower(&checked, &analysis, None).unwrap();
    let LoweredPlan::Ordinary(new) = lower(HELLO).unwrap() else {
        panic!("Hello must have an ordinary plan");
    };
    assert_eq!(new.encode(), old.encode());
    assert_eq!(Plan::decode(&new.encode()).unwrap(), old);
}

fn status_code(plan: &Plan, derive: &str, slot: SlotsId, presence: bool) {
    let body = plan
        .derives
        .iter()
        .find(|row| plan.str(row.name) == derive)
        .unwrap()
        .body;
    let mut expected = vec![Opcode::LoadSlot as u8];
    expected.extend(slot.0.to_le_bytes());
    if presence {
        expected.extend([Opcode::None as u8, Opcode::Ne as u8]);
    }
    expected.push(Opcode::Return as u8);
    assert_eq!(plan.code(body), expected, "{derive}");
}

#[test]
fn named_result_and_collection_status_read_their_own_slots() {
    let longer = NOTES
        .replace(SAVE, &SAVE.replace("write ", "write saved = "))
        .replace(
            "  view\n",
            concat!(
                "  derive saving = pending(saved)\n",
                "  derive saveFailed = failed(saved)\n",
                "  derive saveFailure = failure(saved)\n",
                "  derive opening = pending(notes)\n",
                "  derive usable = current(notes)\n",
                "  derive unavailable = failed(notes)\n",
                "  derive openFailure = failure(notes)\n",
                "  view\n",
            ),
        );
    let (opened, _) = selected(&longer);
    let plan = opened.plan();
    let decl = opened.declaration();
    let site = decl
        .sites
        .iter()
        .find(|s| s.operation == Operation::Put)
        .unwrap();
    let result = site.result.unwrap();
    let pending = site.pending.unwrap();
    let code = plan.code(plan.action(site.action).body);
    assert_eq!(
        &code[site.statement_offset as usize..][..2],
        [Opcode::None as u8, Opcode::Pop as u8]
    );
    status_code(plan, "saving", pending, false);
    status_code(plan, "saveFailed", result, true);
    status_code(plan, "saveFailure", result, false);
    status_code(plan, "opening", decl.pending, false);
    status_code(plan, "usable", decl.current, false);
    status_code(plan, "unavailable", decl.failure, true);
    status_code(plan, "openFailure", decl.failure, false);
}

#[test]
fn ninth_write_is_located_at_the_call_that_crosses_the_bound() {
    let prefix = NOTES.replace("  view\n", "  action ninth\n  view\n");
    let eight = "    add()\n".repeat(8);
    let nine = prefix.replace(
        "  action ninth\n",
        &format!("  action ninth\n{eight}    add()\n"),
    );
    let mut refused = lower(&nine).unwrap_err();
    let error = refused.remove(0);
    assert_eq!(error.id, "lower-collection-write-limit");
    assert_eq!(
        error.span.line as usize,
        nine.lines().position(|s| s == "  action ninth").unwrap() + 10
    );
    assert!(error.message.contains("split the turn"));
}

#[test]
fn a_write_in_a_recursive_action_has_a_located_remedy() {
    let recursive = NOTES.replace(
        "    write notes.add(Note(title=draft))\n",
        "    add()\n    write notes.add(Note(title=draft))\n",
    );
    let file = contract_syntax::parse(&recursive).unwrap();
    let error = contract_types::check(&file, contract_lower::tags::style)
        .err()
        .unwrap();
    assert_eq!(error.id, "syntax-collection-write-cycle");
    assert_eq!(
        error.span.line as usize,
        recursive
            .lines()
            .position(|s| s.contains("write notes.add"))
            .unwrap()
            + 1
    );
    assert!(error.message.contains("bounded action"));
}

#[test]
fn an_action_loop_cannot_contain_a_write() {
    let looped = NOTES.replace(
        "    write notes.add(Note(title=draft))\n",
        "    for n in notes\n      write notes.add(Note(title=draft))\n",
    );
    let error = contract_syntax::parse(&looped).unwrap_err();
    assert_eq!(
        error.span.line as usize,
        looped.lines().position(|s| s.contains("for n")).unwrap() + 1
    );
}

#[test]
fn exclusive_arms_have_the_larger_bound_and_a_direct_ninth_is_refused() {
    let arms = NOTES.replace(
        "  view\n",
        &format!(
            "  action bulk(which: bool)\n    if which\n{}    else\n{}  view\n",
            "      write notes.remove(\"left\")\n".repeat(8),
            "      write notes.remove(\"right\")\n".repeat(8),
        ),
    );
    let (opened, _) = selected(&arms);
    let bulk: Vec<_> = opened
        .declaration()
        .sites
        .iter()
        .filter(|site| opened.plan().str(opened.plan().action(site.action).name) == "bulk")
        .collect();
    assert_eq!(bulk.len(), 16);
    assert!(bulk
        .windows(2)
        .all(|pair| pair[0].statement_offset < pair[1].statement_offset));

    let ninth = arms.replace(
        "    else\n",
        "      write notes.remove(\"overflow\")\n    else\n",
    );
    let errors = lower(&ninth).unwrap_err();
    assert_eq!(errors[0].id, "lower-collection-write-limit");
    assert_eq!(
        errors[0].span.line as usize,
        ninth.lines().position(|s| s.contains("overflow")).unwrap() + 1
    );
    assert!(errors[0].message.contains("split the turn"));
}

#[test]
fn match_counts_only_one_arm() {
    let arms = NOTES.replace(
        "  view\n",
        &format!(
            "  action bulk(key: option<string>)\n    match key\n      case some(k)\n{}      case none\n{}  view\n",
            "        write notes.remove(k)\n".repeat(8),
            "        write notes.remove(\"empty\")\n".repeat(8),
        ),
    );
    let (opened, _) = selected(&arms);
    assert_eq!(opened.declaration().sites.len(), 19);
    let site = &opened.declaration().sites[3];
    assert_eq!(
        opened.plan().code(site.argument)[0],
        Opcode::LoadLocal as u8
    );
}

#[test]
fn inlined_parameters_are_locals_and_placements_share_the_authored_result() {
    let src = NOTES
        .replace(SAVE, &SAVE.replace("write ", "write saved = "))
        .replace(
            "  view\n",
            concat!(
                "  action one(n: Note)\n",
                "    save(n)\n",
                "  action two(n: Note)\n",
                "    let later = n\n",
                "    save(later)\n",
                "    save(n)\n",
                "  derive saving = pending(saved)\n",
                "  view\n",
            ),
        );
    let (opened, _) = selected(&src);
    let plan = opened.plan();
    let puts: Vec<_> = opened
        .declaration()
        .sites
        .iter()
        .filter(|site| site.operation == Operation::Put)
        .collect();
    assert_eq!(puts.len(), 4);
    let result = puts[0].result.unwrap();
    let pending = puts[0].pending.unwrap();
    for (site, action, opcode, index) in [
        (puts[0], "save", Opcode::LoadParam, 0),
        (puts[1], "one", Opcode::LoadLocal, 0),
        (puts[2], "two", Opcode::LoadLocal, 1),
        (puts[3], "two", Opcode::LoadLocal, 1),
    ] {
        assert_eq!(site.result, Some(result));
        assert_eq!(site.pending, Some(pending));
        assert_eq!(plan.str(plan.action(site.action).name), action);
        assert_eq!(&plan.code(site.argument)[..3], [opcode as u8, index, 0]);
    }
    assert!(puts[2].statement_offset < puts[3].statement_offset);
    status_code(plan, "saving", pending, false);
}

#[test]
fn the_declared_key_field_can_follow_other_fields() {
    let src = NOTES.replace(
        "  id: string\n  title: string",
        "  title: string\n  id: string",
    );
    let (opened, _) = selected(&src);
    let plan = opened.plan();
    let decl = opened.declaration();
    assert_eq!(decl.key.0, plan.type_(decl.shape).fields.start + 1);
    let key = plan.code(plan.region(decl.region).key);
    assert_eq!(
        key,
        [
            Opcode::LoadItem as u8,
            0,
            0,
            Opcode::Field as u8,
            1,
            0,
            Opcode::Return as u8
        ]
    );
    let argument = plan.code(decl.sites[0].argument);
    let record = &argument[argument.len() - 6..][..5];
    assert_eq!(record[0], Opcode::Record as u8);
    let shape = exact_plan::TypesId(u32::from_le_bytes(record[1..].try_into().unwrap()));
    let fields: Vec<_> = plan
        .type_(shape)
        .fields
        .iter()
        .map(|id| plan.str(plan.field(id).name))
        .collect();
    assert_eq!(fields, ["title"]);
}

#[test]
fn development_maps_reached_write_markers_without_changing_delivery_bytes() {
    let src = NOTES
        .replace(
            "state draft = \"\"",
            "state draft = \"Unit; Pop; None; Pop\"",
        )
        .replace("  view\n", "  action again(n: Note)\n    save(n)\n  view\n");
    let file = contract_syntax::parse(&src).unwrap();
    let checked =
        contract_types::check_all(&file, true, contract_lower::tags::style, None).unwrap();
    let analysis = contract_analyze::check(&checked).unwrap();
    let (LoweredPlan::Collection(plan, bytes), sites) =
        contract_lower::lower_with_collection_port_mapped(&checked, &analysis, None).unwrap()
    else {
        panic!("mapped lowering must use the selected envelope");
    };
    assert_eq!(bytes, selected(&src).1);
    let authored: Vec<_> = file
        .names
        .collection_writes()
        .map(|(span, _)| *span)
        .collect();
    let expected: Vec<_> = plan
        .declaration()
        .sites
        .iter()
        .zip([authored[0], authored[1], authored[2], authored[1]])
        .map(|(site, span)| {
            (
                (u64::from(site.action.0) << 32) | u64::from(site.statement_offset),
                span,
            )
        })
        .collect();
    assert_eq!(&sites.writes[1..], expected.as_slice());
}

#[test]
fn named_add_binds_its_made_key_only_when_read_later_in_the_action() {
    let src = r#"routes nav
  list "/"
    note "/notes/:id"
  notfound
shape Note
  slug: string
  title: string
collection notes: Note key slug origin
  order (slug)
component Notes
  state draft = ""
  derive creating = pending(added)
  derive silentBusy = pending(silent)
  action createNote
    write added = notes.add(Note(title=draft))
    draft = ""
    nav = push(nav, path("note", added.id))
  action addSilent
    write silent = notes.add(Note(title=draft))
  view
    column
      list virtualized=true height=384 estimated-item-height=48
        for n in notes
          row height=48
            text n.title
"#;
    let (opened, _) = selected(src);
    let plan = opened.plan();
    let sites = &opened.declaration().sites;
    let create = sites
        .iter()
        .find(|s| plan.str(plan.action(s.action).name) == "createNote")
        .unwrap();
    let silent = sites
        .iter()
        .find(|s| plan.str(plan.action(s.action).name) == "addSilent")
        .unwrap();
    let create_code = plan.code(plan.action(create.action).body);
    assert_eq!(
        &create_code[create.statement_offset as usize..][..2],
        [Opcode::None as u8, Opcode::BindLocal as u8]
    );
    assert!(
        create_code
            .windows(3)
            .any(|w| w == [Opcode::LoadLocal as u8, 0, 0]),
        "createNote must load the bound add key from local 0"
    );
    assert_eq!(
        &create_code[create_code.len() - 2..],
        [Opcode::DropLocal as u8, Opcode::Return as u8]
    );
    let silent_code = plan.code(plan.action(silent.action).body);
    assert_eq!(
        &silent_code[silent.statement_offset as usize..][..2],
        [Opcode::None as u8, Opcode::Pop as u8]
    );
    assert!(!silent_code.contains(&(Opcode::BindLocal as u8)));
}

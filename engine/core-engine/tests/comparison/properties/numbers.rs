//! Numeric properties at non-default values on the nodes that consume them.
use super::*;

fn subject_value(prop: PropId) -> (&'static str, f64) {
    use PropId::*;
    match prop {
        TabIndex => (
            r#"view role="tablist"
        button "Tab" role="tab" testId="number""#,
            -1.,
        ),
        AccessibilityHeadingLevel => (r#"text "Title" role="heading" testId="number""#, 3.),
        ScrollTop | ScrollLeft => (
            r#"scroll width=30 height=30 testId="number"
        view width=100 height=100"#,
            12.5,
        ),
        EstimatedItemHeight | EstimatedItemWidth | InitialItemCount => (
            r#"list virtualized=true height=40 testId="number"
        for item in items key=item
          text item.toString()"#,
            3.,
        ),
        AccessibilityPosInSet | AccessibilitySetSize => (
            r#"list
        view role="listitem" testId="number""#,
            3.,
        ),
        Volume | PlaybackVisibilityThreshold => (r#"video "clip.mp4" testId="number""#, 0.25),
        PlaybackRate
        | CurrentTime
        | PreferredPeakBitRate
        | PreferredForwardBufferDuration
        | SeekbackwardOffset
        | SeekforwardOffset => (r#"video "clip.mp4" testId="number""#, 2.5),
        HeadStatus => (r#"head status=404"#, 410.),
        PathLength => (
            r#"svg width=32 height=32
        path d="M0 0L20 20" stroke="red" stroke-dasharray="2 2" testId="number""#,
            8.5,
        ),
        BitmapWidth | BitmapHeight => (r#"canvas testId="number""#, 64.),
        GlassGroup => (
            r#"view testId="number"
        view backgroundMaterial="glass""#,
            12.,
        ),
        Rows => (r#"input aria-label="Text" testId="number""#, 3.),
        Maxlength => (
            r#"input value=v input=edit aria-label="Text" testId="number""#,
            1.,
        ),
        Datetime => (r#"time datetime=0 format="timer" testId="number""#, 120000.),
        Start | End => (r#"progress start=0 end=120000 testId="number""#, 60000.),
        ColSpan | RowSpan => (
            r#"table
        tr
          td testId="number"
            text "left"
          td
            text "right"
        tr
          td
            text "end""#,
            3.,
        ),
        _ => panic!(
            "choose a numeric reader and non-default value for {}",
            prop.name()
        ),
    }
}

pub(super) fn draw(prop: PropId, row: &mut Row) {
    let (source, value) = subject_value(prop);
    let source =
        shown_source(source).replace("  state n = 1", "  state items = [1, 2, 3]\n  state n = 1");
    let base = contract::compile(&source).unwrap_or_else(|e| panic!("{}: {e:?}", prop.name()));
    let node = if prop == PropId::HeadStatus {
        base.nodes
            .iter()
            .position(|n| n.node_type == exact_kernel::NodeType::Head as u8)
            .unwrap()
    } else {
        subject(&base, "number")
    };
    let base = if prop == PropId::Rows {
        drawn(
            &base,
            node,
            PropId::SemanticTag,
            &Form::Literal(Some("textarea".into())),
        )
    } else {
        base
    };
    let base = replace_binding(base, node, prop, None);
    let mut builder = PlanBuilder::from_plan(Plan::decode(&base.encode()).unwrap());
    let expr = builder.constant(&Value::Number(value));
    let plan = bound(builder, node, prop, expr);
    let edits = ["b", "c"];
    match case(&plan, "number", edits, None) {
        Case::Refused(keys) => {
            println!("number {}={value} refused {keys:?}", prop.name());
            let base_keys = exact_core_link::admit(&base).unwrap().missing;
            if matches!(prop, PropId::Rows | PropId::Datetime) {
                assert!(
                    base_keys.is_empty(),
                    "{} subject: {base_keys:?}",
                    prop.name()
                );
            }
            if base_keys.is_empty() {
                assert!(
                    keys.iter()
                        .any(|key| key == &format!("value.prop.{}", prop.name())
                            || key == &format!("prop.{}", prop.name())),
                    "{} {keys:?}",
                    prop.name()
                );
                row.keys.extend(keys);
                row.counts[4] += 1;
            } else {
                assert!(
                    keys.iter().any(|k| base_keys.contains_key(k)),
                    "{}: {keys:?}",
                    prop.name()
                );
                row.subject_refused += 1;
            }
            let seen = |p| reference_alone(p, "number", None, edits);
            let with = seen(&plan);
            row.refused_given += usize::from(with.is_some() && with != seen(&base));
        }
        Case::Ran(run) => {
            println!(
                "number {}={value} class {} {:?}",
                prop.name(),
                run.class(),
                run.other.as_ref().or(run.summed.as_ref())
            );
            row.counts[run.class()] += 1;
            if let Some(detail) = run.other.or(run.summed) {
                row.detail.get_or_insert(detail);
            }
            if let Case::Ran(plain) = case(&base, "number", edits, None) {
                for host in 0..2 {
                    row.given[host] += usize::from(
                        run.given
                            .iter()
                            .map(|g| g[host])
                            .ne(plain.given.iter().map(|g| g[host])),
                    );
                }
            }
        }
    }
}

#[test]
fn every_numeric_property_on_its_reader_agrees_or_refuses_by_name() {
    let mut wrong = vec![];
    for prop in PropId::ALL {
        if matches!(prop.kind(), PropKind::Int | PropKind::Float) {
            let mut row = Row::default();
            draw(prop, &mut row);
            if row.counts[2] + row.counts[3] != 0 {
                wrong.push((prop.name(), row.detail));
            }
        }
    }
    assert!(wrong.is_empty(), "{wrong:?}");
}

#[test]
fn the_textarea_draw_changes_the_reference_fields_intrinsic_height() {
    let source = shown_source(r#"input aria-label="Text" testId="number""#);
    let base = contract::compile(&source).unwrap();
    let node = subject(&base, "number");
    let base = drawn(
        &base,
        node,
        PropId::SemanticTag,
        &Form::Literal(Some("textarea".into())),
    );
    let height = |rows| {
        let mut builder = PlanBuilder::from_plan(base.clone());
        let expr = builder.constant(&Value::Number(rows));
        let plan = bound(builder, node, PropId::Rows, expr);
        let mut host = reference_host(&plan).unwrap();
        host.engine.open("/").unwrap();
        host.receive().unwrap().unwrap();
        let Ok(Answered::Node(Some(id))) = host.engine.sync(Question::Find {
            test_id: "number".into(),
        }) else {
            panic!("reference textarea was absent");
        };
        host.scene.item(id).unwrap().node.height
    };
    let (two, three) = (height(2.), height(3.));
    assert!(two > 0.);
    assert_eq!(three, two * 1.5);
    println!("textarea intrinsic height: two rows {two:?}, three rows {three:?}");
}

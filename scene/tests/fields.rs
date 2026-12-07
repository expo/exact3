#![cfg(exact_native)]
use exact_kernel::Kernel;
use exact_runner::Runner;
use exact_scene::*;
fn tables(attributes: &str) -> Result<Tables, String> {
    let source =
        format!("component App\n  view\n    input aria-label=\"Field\" value=\"\" {attributes}\n");
    let plan = contract::compile(&source).unwrap();
    let runner = Runner::boot(plan, (), Kernel::with_monospace(), Default::default(), "/").unwrap();
    walk(runner.kernel(), &Facts::default())
}
#[test]
fn fields_carry_every_trait_and_refuse_tokens_without_a_platform_meaning() {
    // An added field requires operations here instead of disappearing from acceptance.
    let FieldHints {
        node: _,
        capitalization: _,
        keyboard: _,
        returnkey: _,
        content: _,
        correction_off: _,
        spelling_off: _,
        secure: _,
        coloured: _,
        light: _,
        dark: _,
        placeholder_offset: _,
        placeholder_count: _,
    } = FieldHints::default();
    let t=tables("placeholder=\"Name\" autocapitalize=\"words\" autocomplete=\"section-account shipping name\" enterkeyhint=\"send\" inputmode=\"decimal\"").unwrap();
    let (r, text) = t.sides.fields.values().next().unwrap();
    assert_eq!(text, "Name");
    assert_eq!(r.capitalization, field_capitalization("words").unwrap());
    assert_eq!(r.content, field_content("name").unwrap());
    assert_eq!(r.returnkey, field_returnkey("send").unwrap());
    assert_eq!(r.keyboard, field_keyboard("decimal").unwrap());
    for value in ["country", "tel-local", "impp", "transaction-amount", "photo"] {
        assert!(tables(&format!("autocomplete=\"{value}\"")).unwrap_err().contains(value));
    }
    assert!(tables("enterkeyhint=\"previous\"").unwrap_err().contains("previous"));
    let t = tables("autocomplete=\"off\"").unwrap();
    let r = t.sides.fields.values().next().unwrap().0;
    assert_eq!((r.content, r.correction_off, r.spelling_off), (0, 1, 1));
    let t = tables("").unwrap();
    let (r, text) = t.sides.fields.values().next().unwrap();
    assert_eq!((r.content, r.correction_off, r.spelling_off), (0, 0, 0));
    assert!(text.is_empty());
}

#[test]
fn publication_projects_field_policy_flags() {
    for rows in [8, 64] {
        let source = format!(
            "component App\n  view\n    column\n      input aria-label=\"Field\"\n      for row in range({rows}) key=row\n        text `${{row}}`\n"
        );
        let plan = contract::compile(&source).unwrap();
        let runner =
            Runner::boot(plan, (), Kernel::with_monospace(), Default::default(), "/").unwrap();
        let policy = |_: &exact_kernel::NodeRef<'_>, flags| {
            if flags & flag::EDITABLE == 0 {
                return 0;
            }
            flag::FIELDPOLICY
        };
        let facts = Facts { input_flags: Some(&policy), ..Facts::default() };
        let mut producer = Producer::new(1, 1).unwrap();
        producer.publish(runner.kernel(), &facts).unwrap().unwrap();
        let shown = producer.snapshot().tables();
        assert!(shown.items.len() > rows);
        let count = |flag| shown.items.iter().filter(|item| item.node.flags & flag != 0).count();
        assert_eq!(count(flag::EDITABLE), 1);
        assert_eq!(count(flag::FIELDPOLICY), 1);
    }
}
#[test]
#[cfg(exact_native)]
fn native_event_wire_values_keep_the_field_reservations() {
    use exact_scene::NativeEvent;
    use exact_scene::NativeEvent::*;

    for (wire, event) in [
        (0, Activate),
        (1, Close),
        (2, RequestClose),
        (3, Navigate),
        (6, Key),
        (7, HoverEnter),
        (8, HoverLeave),
        (9, SwipeRight),
        (10, SwipeLeft),
        (11, DetentRelease),
        (12, HeightRelease),
        (13, TransformRelease),
        (14, DoubleTap),
        (15, LongPress),
        (16, PanRelease),
    ] {
        assert_eq!(event as u32, wire, "{}", event.name());
        assert_eq!(NativeEvent::of(wire), Some(event));
        assert_eq!(NativeEvent::named(event.name()), Some(event));
    }
    #[cfg(exact_canvas_field_events)]
    {
        assert_eq!(Focus as u32, 4);
        assert_eq!(Blur as u32, 5);
        assert_eq!(NativeEvent::of(4), Some(Focus));
        assert_eq!(NativeEvent::of(5), Some(Blur));
    }
    #[cfg(not(exact_canvas_field_events))]
    {
        assert_eq!(NativeEvent::of(4), None);
        assert_eq!(NativeEvent::of(5), None);
    }
    assert_eq!(NativeEvent::of(17), None);
}

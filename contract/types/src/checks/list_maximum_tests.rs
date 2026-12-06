use super::{can_unify, Ty};

#[test]
fn bounded_list_compatibility_is_directional_at_each_level() {
    let number = || Box::new(Ty::Number);
    let open = Ty::List(number());
    let short = Ty::BoundedList(number(), 2);
    let long = Ty::BoundedList(number(), 8);
    let text = Ty::BoundedList(Box::new(Ty::String), 2);
    let wrapper: [fn(Ty) -> Ty; 3] = [
        |ty| ty,
        |ty| Ty::Option(Box::new(ty)),
        |ty| Ty::List(Box::new(ty)),
    ];
    for wrap in wrapper {
        for (want, have, accepts) in [
            (&open, &short, true),
            (&short, &open, false),
            (&long, &short, true),
            (&short, &long, false),
            (&short, &short, true),
            (&short, &text, false),
        ] {
            let (want, have) = (wrap(want.clone()), wrap(have.clone()));
            assert_eq!(can_unify(&want, &have), accepts, "{want} accepts {have}");
        }
    }
}

#[test]
fn compatibility_preserves_unknowns_nested_types_and_action_wildcards() {
    let atoms = vec![
        Ty::Number,
        Ty::String,
        Ty::Bool,
        Ty::Unit,
        Ty::Unknown,
        Ty::Record("A".into()),
        Ty::Record("B".into()),
        Ty::Action(vec![]),
    ];
    let mut types = atoms.clone();
    for t in &atoms {
        types.push(Ty::Option(Box::new(t.clone())));
        types.push(Ty::List(Box::new(t.clone())));
        types.push(Ty::Action(vec![t.clone()]));
        types.push(Ty::Option(Box::new(Ty::List(Box::new(t.clone())))));
        for u in &atoms {
            types.push(Ty::Action(vec![t.clone(), u.clone()]));
        }
    }
    for a in &types {
        for b in &types {
            if let Some(joined) = a.unify(b) {
                assert!(can_unify(&joined, a), "{joined:?} <- {a:?}");
                assert!(can_unify(&joined, b), "{joined:?} <- {b:?}");
            } else {
                assert!(!can_unify(a, b), "{a:?} / {b:?}");
            }
        }
    }
    assert!(can_unify(&Ty::Option(Box::new(Ty::Number)), &Ty::Number));
    assert!(!can_unify(&Ty::Number, &Ty::Option(Box::new(Ty::Number))));
}

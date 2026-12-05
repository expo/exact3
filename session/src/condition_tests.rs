use super::*;

#[test]
fn seeded_non_boolean_admission_is_refused() {
    let app = Path::new(env!("CARGO_MANIFEST_DIR")).join("../apps/notes");
    let accepts = |boolean| match compile_checked(&app, "nav", boolean) {
        Err(message) if message.contains("boolean") && message.contains("record") => Ok(()),
        _ => Err("non-boolean admission"),
    };
    assert_eq!(accepts(true), Ok(()));
    assert_eq!(accepts(false), Err("non-boolean admission"));
    eprintln!("seed non-boolean admission: refused");
}

#[test]
fn seeded_stale_state_is_refused() {
    let acceptance = |current: bool| {
        let seen = observation(
            "draft == \"ready\"",
            vec![current.to_string(), "\"ready\"".into(), "\"ready\"".into()],
        );
        match seen {
            Ok(text) if text.contains("true") => Ok(()),
            _ => Err("stale state"),
        }
    };
    assert_eq!(acceptance(true), Ok(()));
    assert_eq!(acceptance(false), Err("stale state"));
    eprintln!("seed expression answered from stale state: refused");
}

#[test]
fn seeded_applied_without_presentation_is_refused() {
    let acceptance = |use_applied| {
        let seen = presented(7, 7, if use_applied { 7 } else { 6 }, 7, false);
        match seen {
            Err(text) if text.contains("presented 6") => Ok(()),
            _ => Err("applied is not presented"),
        }
    };
    assert_eq!(acceptance(false), Ok(()));
    assert_eq!(acceptance(true), Err("applied is not presented"));
    eprintln!("seed host holds at applied before presentation: refused");
}

#[test]
fn seeded_nameless_miss_is_refused() {
    let acceptance = |erase| {
        let mut missed = observation(
            "draft == \"ready\"",
            vec!["false".into(), "\"\"".into(), "\"ready\"".into()],
        )
        .unwrap_err();
        if erase {
            missed.clear();
        }
        if ["false", "left", "right", "ready"]
            .iter()
            .all(|word| missed.contains(word))
        {
            Ok(())
        } else {
            Err("nameless miss")
        }
    };
    assert_eq!(acceptance(false), Ok(()));
    assert_eq!(acceptance(true), Err("nameless miss"));
    eprintln!("seed miss names nothing: refused");
}

use super::captured_inputs::CapturedInputs;
use std::path::PathBuf;

pub(super) fn uses_share(plan: &exact_plan::Plan) -> bool {
    exact_core_plan::any_command(plan, |name, _| name == "share")
}

pub(super) fn emit_drain(
    inputs: Option<CapturedInputs>,
    sources: &mut Vec<PathBuf>,
    header: &mut String,
    swift: &mut String,
) {
    // The image companion shares its first member with the captured session.
    let root = crate::root();
    let base = inputs.map_or("exact_session_", CapturedInputs::prefix);
    sources.push(root.join("apple/swift/FieldCommands.swift"));
    *header += &format!(
                "uint32_t {base}take_host_commands(void *, void *, void (*)(void *, uint32_t, uint32_t));\n\
                 uint32_t {base}acknowledge_host_commands(void *, const ExactSceneAcknowledgement *, void *, void (*)(void *, uint32_t, uint32_t));\n"
            );
    *swift += &format!(
        "let takeFieldCommands = {base}take_host_commands\n\
                 let acknowledgeFieldCommands = {base}acknowledge_host_commands\n"
    );
}

pub(super) fn emit(
    inputs: Option<CapturedInputs>,
    has_drain: bool,
    share: bool,
    reveal: bool,
    sources: &mut Vec<PathBuf>,
    header: &mut String,
    swift: &mut String,
) {
    if !has_drain && (share || reveal) {
        emit_drain(inputs, sources, header, swift);
    }
    if share {
        sources.push(crate::root().join("apple/swift/ShareRequest.swift"));
        sources.push(crate::root().join("apple/swift/Share.swift"));
    }
    if reveal {
        sources.push(crate::root().join("apple/swift/Reveal.swift"));
    }
}

#[test]
fn a_share_without_a_field_selects_one_acknowledged_command_drain() {
    let plan = contract::compile(
        r#"component App:
  action send:
    share(text="Hello")
  task ready mount:
    after(100, send)
  view:
    text "Share"
"#,
    )
    .unwrap();
    assert!(uses_share(&plan));
    let inputs = CapturedInputs::for_plan(&plan, true, false, false, false).unwrap();
    assert!(inputs.shown);
    for field_drain in [true, false] {
        let (mut header, mut registry, mut sources) = (String::new(), String::new(), Vec::new());
        if field_drain {
            emit_drain(Some(inputs), &mut sources, &mut header, &mut registry);
        }
        emit(
            Some(inputs),
            field_drain,
            true,
            true,
            &mut sources,
            &mut header,
            &mut registry,
        );
        for name in [
            "FieldCommands.swift",
            "ShareRequest.swift",
            "Share.swift",
            "Reveal.swift",
        ] {
            assert_eq!(
                sources.iter().filter(|path| path.ends_with(name)).count(),
                1
            );
        }
        for name in ["take_host_commands", "acknowledge_host_commands"] {
            assert_eq!(header.matches(name).count(), 1);
            assert_eq!(registry.matches(name).count(), 1);
        }
        assert!(!sources.iter().any(|path| path.ends_with("Field.swift")));
    }
}

#[test]
fn a_reveal_without_fields_or_sharing_selects_the_session_drain() {
    let (mut header, mut registry, mut sources) = (String::new(), String::new(), Vec::new());
    emit(
        None,
        false,
        false,
        true,
        &mut sources,
        &mut header,
        &mut registry,
    );
    assert_eq!(sources.len(), 2);
    assert!(sources.iter().any(|p| p.ends_with("Reveal.swift")));
    assert!(sources.iter().any(|p| p.ends_with("FieldCommands.swift")));
    assert!(header.contains("exact_session_take_host_commands"));
    assert!(registry.contains("exact_session_acknowledge_host_commands"));
}

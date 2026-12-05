use super::*;

#[test]
fn process_is_forbidden_in_every_execution_mode() {
    for mode in [
        ExecutionMode::StatelessCall,
        ExecutionMode::StatefulActor,
        ExecutionMode::BuildBake,
        ExecutionMode::DrivenVerify,
    ] {
        assert_eq!(
            global_access("process", mode, false),
            GlobalAccess::Forbidden
        );
        assert_eq!(
            global_access("process", mode, true),
            GlobalAccess::Forbidden
        );
    }
}

#[test]
fn stateless_mode_forbids_network_and_timers_while_actor_mode_gates_them() {
    for name in ["fetch", "WebSocket", "EventSource"] {
        assert_eq!(
            global_access(name, ExecutionMode::StatelessCall, false),
            GlobalAccess::Forbidden
        );
        assert_eq!(
            global_access(name, ExecutionMode::StatefulActor, true),
            GlobalAccess::GrantChecked
        );
    }
    for name in ["setTimeout", "clearTimeout", "setInterval", "clearInterval"] {
        assert_eq!(
            global_access(name, ExecutionMode::StatelessCall, false),
            GlobalAccess::Forbidden
        );
        assert_eq!(
            global_access(name, ExecutionMode::StatefulActor, true),
            GlobalAccess::Allowed
        );
    }
}

#[test]
fn seeded_ambient_escapes_and_eval_are_forbidden_across_all_modes() {
    for name in [
        "eval",
        "Function",
        "XMLHttpRequest",
        "indexedDB",
        "caches",
        "importScripts",
    ] {
        assert_eq!(
            global_access(name, ExecutionMode::StatefulActor, true),
            GlobalAccess::Forbidden
        );
        assert_eq!(
            global_access(name, ExecutionMode::StatelessCall, false),
            GlobalAccess::Forbidden
        );
    }
}

#[test]
fn build_bake_marks_clock_and_entropy_as_tainting() {
    for name in ["Date", "performance", "crypto"] {
        assert_eq!(
            global_access(name, ExecutionMode::BuildBake, false),
            GlobalAccess::MarkedTaintsBuild
        );
        assert_eq!(
            global_access(name, ExecutionMode::DrivenVerify, false),
            GlobalAccess::Allowed
        );
    }
}

#[test]
fn buffer_requires_manifest_opt_in() {
    assert_eq!(
        global_access("Buffer", ExecutionMode::StatelessCall, false),
        GlobalAccess::OptInManifest
    );
    assert_eq!(
        global_access("Buffer", ExecutionMode::StatefulActor, true),
        GlobalAccess::OptInManifest
    );
}

use exact_js_api::{EngineConfig, ExecutionMode, JsEngine, RuntimeFault};
use exact_js_ibex::{ActorState, IbexActorRuntime, IbexEngine};
use exact_js_ibex_compile::compile_module;
use exact_plan::Value;

#[test]
fn ibex3_enforces_typeof_process_undefined_and_disables_eval_and_function() {
    let module = compile_module(
        "confinement.js",
        r#"
export function checkConfinement() {
    const processAbsent = typeof process === "undefined";
    let evalBlocked = false;
    try { eval("1 + 1"); } catch (_e) { evalBlocked = true; }
    let fnBlocked = false;
    try { new Function("return 1")(); } catch (_e) { fnBlocked = true; }
    let fetchAbsent = typeof fetch === "undefined";
    let xhrAbsent = typeof XMLHttpRequest === "undefined";
    let idbAbsent = typeof indexedDB === "undefined";
    return processAbsent && evalBlocked && fnBlocked && fetchAbsent && xhrAbsent && idbAbsent;
}
"#,
    )
    .expect("compile confinement module");

    let mut engine = IbexEngine::new(EngineConfig::default()).unwrap();
    let outcome = engine
        .call_stateless(&module, "checkConfinement", &[], None)
        .expect("call checkConfinement");
    assert_eq!(
        Value::from_bytes(&outcome.value_bytes).unwrap(),
        Value::Bool(true)
    );
}

#[test]
fn ibex3_beta_sdk_pkce_sha256_and_validation_run_deterministically() {
    let module = compile_module(
        "beta_sdk.js",
        r#"
export async function pkceAndValidate(input) {
    if (typeof input !== "string" || input.length < 3) {
        return "invalid";
    }
    const bytes = new Uint8Array(input.length);
    for (let i = 0; i < input.length; i++) bytes[i] = input.charCodeAt(i);
    const digest = await crypto.subtle.digest("SHA-256", bytes);
    const view = new Uint8Array(digest);
    const uuid = crypto.randomUUID();
    return view.length === 32 && uuid.length === 36 ? uuid : "bad";
}
"#,
    )
    .expect("compile beta sdk module");

    let cfg = EngineConfig {
        agent_seed: Some(0x1209_0001),
        ..EngineConfig::default()
    };
    let mut e1 = IbexEngine::new(cfg.clone()).unwrap();
    let mut e2 = IbexEngine::new(cfg).unwrap();
    let o1 = e1
        .call_stateless(
            &module,
            "pkceAndValidate",
            &[Value::str("notes-verifier")],
            None,
        )
        .unwrap();
    let o2 = e2
        .call_stateless(
            &module,
            "pkceAndValidate",
            &[Value::str("notes-verifier")],
            None,
        )
        .unwrap();
    assert_eq!(
        o1.value_bytes, o2.value_bytes,
        "seeded verify runs must be deterministic"
    );
    assert_eq!(o1.entropy_draws, 1);
}

#[test]
fn seeded_actor_runtime_fences_epoch_grants_timers_build_taint_and_shutdown() {
    let module = compile_module(
        "actor.js",
        r#"
export function readRand() { return Math.random(); }
export function echo(x) { return x; }
"#,
    )
    .unwrap();

    // BuildBake mode must refuse calls tainted by entropy reads (LLP 1209.001 D1).
    let mut baker = IbexActorRuntime::new(
        EngineConfig {
            agent_seed: Some(7),
            ..EngineConfig::default()
        },
        1,
        ExecutionMode::BuildBake,
        [],
    )
    .unwrap();
    assert!(matches!(
        baker.call_turn(1, &module, "readRand", &[], None),
        Err(RuntimeFault::ForbiddenGlobal { .. })
    ));
    assert!(baker
        .call_turn(1, &module, "echo", &[Value::Number(42.0)], None)
        .is_ok());

    // StatefulActor enforces origin grants, epoch fencing, deterministic timers, and D4 shutdown.
    let mut actor = IbexActorRuntime::new(
        EngineConfig {
            agent_seed: Some(99),
            ..EngineConfig::default()
        },
        5,
        ExecutionMode::StatefulActor,
        ["https://api.notes.example".into()],
    )
    .unwrap();
    assert!(actor
        .check_origin_grant("https://api.notes.example/v1/notes")
        .is_ok());
    assert!(actor
        .check_origin_grant("https://api.notes.example:443/v1/notes")
        .is_ok());
    assert!(actor
        .check_origin_grant("HTTPS://API.NOTES.EXAMPLE/v1/notes")
        .is_ok());
    assert!(matches!(
        actor.check_origin_grant("https://api.notes.example:8443/v1/notes"),
        Err(RuntimeFault::ForbiddenGlobal { .. })
    ));
    assert!(matches!(
        actor.check_origin_grant("https://evil.example/steal"),
        Err(RuntimeFault::ForbiddenGlobal { .. })
    ));

    // Allowed origins themselves are normalized on construction (uppercase + default port).
    let norm_actor = IbexActorRuntime::new(
        EngineConfig::default(),
        6,
        ExecutionMode::StatefulActor,
        ["HTTPS://API.NOTES.EXAMPLE:443".into()],
    )
    .unwrap();
    assert!(norm_actor
        .check_origin_grant("https://api.notes.example/v1")
        .is_ok());
    assert!(matches!(
        actor.call_turn(4, &module, "echo", &[Value::Number(1.0)], None),
        Err(RuntimeFault::EngineRetired { .. })
    ));

    let t1 = actor.schedule_timer(50, None, "refresh").unwrap();
    let t2 = actor.schedule_timer(25, Some(25), "heartbeat").unwrap();
    let due1 = actor.advance_clock_ms(30);
    assert_eq!(due1.len(), 1);
    assert_eq!(due1[0].id, t2);
    assert!(actor.cancel_timer(t1));
    let due2 = actor.advance_clock_ms(30);
    assert_eq!(due2.len(), 1);
    assert_eq!(due2[0].id, t2);

    let cancelled = actor.begin_shutdown();
    assert_eq!(cancelled, 1);
    assert_eq!(actor.state(), ActorState::Closed);
    assert_eq!(actor.live_vm_count(), 0);
    assert!(matches!(
        actor.call_turn(5, &module, "echo", &[Value::Number(1.0)], None),
        Err(RuntimeFault::EngineRetired { .. })
    ));
}

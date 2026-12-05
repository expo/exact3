//! Pair C `RealmTemplate` bursts, ordinary `[[Get]]` seam parity, detached buffers,
//! and containment tests for `exact-js-ibex` (`LLP 1208` D2, D3, D5).

use exact_engine_api::{Call, Reply};
use exact_js_api::{
    BytecodeFormat, CallSignature, EngineConfig, JsEngine, RuntimeFault, StatelessDispatcher,
};
use exact_js_ibex::{IbexEngine, IbexRuntime};
use exact_js_ibex_compile::compile_module;
use exact_js_value::Shape;
use exact_plan::Value;
use std::collections::BTreeMap;

#[test]
fn pair_c_realm_template_20_call_burst_has_zero_cross_call_leakage() {
    let module = compile_module(
        "counter.ts",
        r#"
        let calls = 0;
        const scratch: number[] = [];
        export function bump(x: number): { value: number; uuid: string; frozen: boolean } {
            calls += 1;
            scratch.push(x);
            console.log("bump", x, calls);
            return {
                value: x * 10 + calls + scratch.length,
                uuid: crypto.randomUUID(),
                frozen: Object.isFrozen(Object.prototype),
            };
        }
        "#,
    )
    .expect("compiles TS to .ibc");
    assert_eq!(module.format, BytecodeFormat::Ibex);

    let sig = CallSignature {
        args: vec![Shape::Number],
        result: Some(Shape::Record(vec![
            ("value".into(), Shape::Number),
            ("uuid".into(), Shape::String),
            ("frozen".into(), Shape::Bool),
        ])),
    };

    let cfg = EngineConfig {
        agent_seed: Some(0x5eed_cafe),
        ..EngineConfig::default()
    };
    let mut engine = IbexEngine::new(cfg.clone()).unwrap();
    let mut seen_uuids = Vec::new();
    for i in 0..20u32 {
        let out = engine
            .call_stateless(&module, "bump", &[Value::Number(i as f64)], Some(&sig))
            .expect("call succeeds");
        assert!(
            engine.last_used_template(),
            "expected Pair C template reset"
        );
        assert_eq!(out.entropy_draws, 1);
        assert_eq!(out.console_lines, vec![format!("[log] bump {i} 1")]);
        let Value::Record(fields) = Value::from_bytes(&out.value_bytes).unwrap() else {
            panic!("expected record");
        };
        assert_eq!(fields[0], Value::Number((i as f64) * 10.0 + 2.0));
        let uuid = fields[1].as_str().unwrap().to_owned();
        assert_eq!(uuid.len(), 36);
        assert!(!seen_uuids.contains(&uuid), "UUID stream must advance");
        seen_uuids.push(uuid);
        assert_eq!(fields[2], Value::Bool(true));
    }
    assert_eq!(engine.template_resets(), 20);
    assert_eq!(engine.fresh_fallbacks(), 0);

    // Determinism check: a second engine with the same agent_seed produces identical UUIDs.
    let mut replay = IbexEngine::new(cfg).unwrap();
    for (i, expected_uuid) in seen_uuids.iter().enumerate() {
        let out = replay
            .call_stateless(&module, "bump", &[Value::Number(i as f64)], Some(&sig))
            .unwrap();
        let Value::Record(fields) = Value::from_bytes(&out.value_bytes).unwrap() else {
            panic!("expected record");
        };
        assert_eq!(fields[1].as_str().unwrap(), expected_uuid.as_str());
    }
}

#[test]
fn init_time_host_cap_invocation_falls_back_cleanly_to_fresh_eval() {
    let module = compile_module(
        "init_cap.ts",
        r#"
        const bootId = crypto.randomUUID();
        console.warn("boot", bootId.length);
        export function getBootId(): string {
            return bootId;
        }
        "#,
    )
    .unwrap();
    let sig = CallSignature {
        args: vec![],
        result: Some(Shape::String),
    };
    let mut engine = IbexEngine::new(EngineConfig {
        agent_seed: Some(7),
        ..EngineConfig::default()
    })
    .unwrap();
    let out1 = engine
        .call_stateless(&module, "getBootId", &[], Some(&sig))
        .unwrap();
    assert!(!engine.last_used_template());
    assert_eq!(out1.entropy_draws, 1);
    assert_eq!(out1.console_lines, vec!["[warn] boot 36".to_string()]);
    let out2 = engine
        .call_stateless(&module, "getBootId", &[], Some(&sig))
        .unwrap();
    assert!(!engine.last_used_template());
    assert_ne!(out1.value_bytes, out2.value_bytes);
    assert_eq!(engine.template_resets(), 0);
    assert_eq!(engine.fresh_fallbacks(), 2);
}

#[test]
fn seam_ordinary_get_invokes_getters_proxies_and_refuses_non_finite() {
    let module = compile_module(
        "seam.ts",
        r#"
        export function getterRecord(): { a: number; b: string } {
            const obj: any = {};
            let count = 0;
            Object.defineProperty(obj, "a", { get() { count += 1; return 40 + count; }, enumerable: true });
            Object.defineProperty(obj, "b", { get() { return "seen-" + count; }, enumerable: true });
            return obj;
        }
        export function proxyRecord(): { a: number; b: string } {
            return new Proxy({ a: 1, b: "raw" }, {
                get(target, prop) {
                    if (prop === "a") return 99;
                    if (prop === "b") return "from-proxy";
                    return (target as any)[prop];
                },
                ownKeys() {
                    while (true) {}
                }
            });
        }
        export function throwingGetter(): { a: number; b: string } {
            return {
                get a() { throw new Error("boom-getter"); },
                b: "ok",
            };
        }
        export function nanNumber(): number {
            return NaN;
        }
        "#,
    )
    .unwrap();

    let rec_sig = CallSignature {
        args: vec![],
        result: Some(Shape::Record(vec![
            ("a".into(), Shape::Number),
            ("b".into(), Shape::String),
        ])),
    };
    let num_sig = CallSignature {
        args: vec![],
        result: Some(Shape::Number),
    };

    let mut engine = IbexEngine::new(EngineConfig::default()).unwrap();

    let g = engine
        .call_stateless(&module, "getterRecord", &[], Some(&rec_sig))
        .unwrap();
    assert_eq!(
        Value::from_bytes(&g.value_bytes).unwrap(),
        Value::record(vec![Value::Number(41.0), Value::str("seen-1")])
    );

    // Proxy ownKeys() trap must NEVER be called while reading declared fields.
    let p = engine
        .call_stateless(&module, "proxyRecord", &[], Some(&rec_sig))
        .unwrap();
    assert_eq!(
        Value::from_bytes(&p.value_bytes).unwrap(),
        Value::record(vec![Value::Number(99.0), Value::str("from-proxy")])
    );

    let err = engine
        .call_stateless(&module, "throwingGetter", &[], Some(&rec_sig))
        .unwrap_err();
    assert!(matches!(err, RuntimeFault::RuntimeError { detail } if detail.contains("boom-getter")));
    assert!(!engine.is_retired());

    let err = engine
        .call_stateless(&module, "nanNumber", &[], Some(&num_sig))
        .unwrap_err();
    assert!(matches!(err, RuntimeFault::RuntimeError { detail } if detail.contains("non-finite")));
}

#[test]
fn detached_buffer_scope_detaches_retained_view_on_return() {
    let module = compile_module(
        "detach.ts",
        r#"
        let leaked: Uint8Array | null = null;
        export function take(buf: ArrayBuffer): number {
            leaked = new Uint8Array(buf);
            return leaked[0] + leaked[1] + leaked.byteLength;
        }
        export function inspectAfter(): number {
            return leaked ? leaked.byteLength : -1;
        }
        "#,
    )
    .unwrap();

    let mut engine = IbexEngine::new(EngineConfig::default()).unwrap();
    let v = engine
        .call_with_detached_buffer(&module, "take", None, &[10, 20, 30])
        .unwrap();
    assert_eq!(v, Value::Number(33.0));

    let after = engine
        .call_with_detached_buffer(&module, "take", Some("inspectAfter"), &[10, 20, 30])
        .unwrap();
    assert_eq!(after, Value::Number(0.0));
}

#[test]
fn containment_oom_timeout_retirement_and_stateless_dispatcher_replacement() {
    let module = compile_module(
        "hazards.ts",
        r#"
        export function spin(): number { while (true) {} }
        export function oomArrayBuffer(): number {
            const kept: Uint8Array[] = [];
            while (true) kept.push(new Uint8Array(1024 * 1024));
        }
        export function ok(n: number): number { return n * 2 + 1; }
        export async function digestLen(): Promise<number> {
            const bytes = new Uint8Array([1, 2, 3, 4]);
            const digest = await crypto.subtle.digest("SHA-256", bytes);
            return digest.byteLength;
        }
        export function pending(): Promise<number> {
            return new Promise(() => {});
        }
        "#,
    )
    .unwrap();

    let tight = EngineConfig {
        memory_limit_bytes: 8 * 1024 * 1024,
        runaway_timeout_ms: 80,
        ..EngineConfig::default()
    };

    let mut sigs = BTreeMap::new();
    sigs.insert(
        "spin".into(),
        CallSignature {
            args: vec![],
            result: Some(Shape::Number),
        },
    );
    sigs.insert(
        "oomArrayBuffer".into(),
        CallSignature {
            args: vec![],
            result: Some(Shape::Number),
        },
    );
    sigs.insert(
        "ok".into(),
        CallSignature {
            args: vec![Shape::Number],
            result: Some(Shape::Number),
        },
    );
    sigs.insert(
        "digestLen".into(),
        CallSignature {
            args: vec![],
            result: Some(Shape::Number),
        },
    );
    sigs.insert(
        "pending".into(),
        CallSignature {
            args: vec![],
            result: Some(Shape::Number),
        },
    );

    // 1. Runaway timeout retires VM (live_vm_count == 0) and dispatcher replaces cleanly.
    let mut dispatcher = StatelessDispatcher::new(
        tight.clone(),
        |cfg| IbexEngine::new(cfg.clone()),
        module.clone(),
        sigs.clone(),
    )
    .unwrap();

    let Reply::Called(Err(fail)) = dispatcher.answer(&Call {
        capability: (),
        target: "spin".into(),
        source: "spin".into(),
        args: Value::list(vec![]).to_bytes(),
    }) else {
        panic!("expected timeout failure");
    };
    assert!(fail.message.starts_with("[js:timeout]"), "{}", fail.message);
    assert_eq!(dispatcher.live_vm_count(), 0, "0 retained dead VMs");

    // Next call replaces the retired VM automatically and succeeds via call_stateless_bytes!
    let Reply::Called(Ok(bytes)) = dispatcher.answer(&Call {
        capability: (),
        target: "ok".into(),
        source: "ok".into(),
        args: Value::list(vec![Value::Number(21.0)]).to_bytes(),
    }) else {
        panic!("expected recovery after replacement");
    };
    assert_eq!(Value::from_bytes(&bytes).unwrap(), Value::Number(43.0));
    assert_eq!(dispatcher.replacements(), 1);

    // 2. External Uint8Array OOM retires VM cleanly.
    let Reply::Called(Err(fail)) = dispatcher.answer(&Call {
        capability: (),
        target: "oomArrayBuffer".into(),
        source: "oomArrayBuffer".into(),
        args: Value::list(vec![]).to_bytes(),
    }) else {
        panic!("expected OOM failure");
    };
    assert!(
        fail.message.starts_with("[js:oom]") || fail.message.starts_with("[js:timeout]"),
        "{}",
        fail.message
    );
    assert_eq!(dispatcher.live_vm_count(), 0);

    // 3. Host carrier external ArrayBuffer OOM cap test.
    let mut oom_eng = IbexEngine::new(tight.clone()).unwrap();
    let err = oom_eng
        .test_carrier_buffer_oom(32, 1024 * 1024)
        .unwrap_err();
    assert!(matches!(err, RuntimeFault::MemoryLimitExceeded { .. }));
    assert!(oom_eng.is_retired());
    assert_eq!(oom_eng.live_vm_count(), 0);

    // 4. Async crypto.subtle.digest resolves cleanly via microtask drain; unsettled Promise refused.
    let mut rt = IbexRuntime::from_bytecode("hazards", module.bytes, sigs, tight).unwrap();
    assert_eq!(rt.call("digestLen", &[]).unwrap(), Value::Number(32.0));
    let pending_err = rt.call("pending", &[]).unwrap_err();
    assert!(
        pending_err.to_string().contains("[js:unsettled-microtask]"),
        "{pending_err}"
    );
}

#[test]
fn seeded_math_random_uses_session_crypto_and_disqualifies_top_level_template() {
    // 1. Exported Math.random() draws from SessionCrypto (deterministic under agent_seed)
    //    and increments CallOutcome.entropy_draws across Pair C template resets.
    let module = compile_module(
        "rng.ts",
        r#"
        export function sample(): number {
            return Math.random() + Math.random();
        }
        "#,
    )
    .unwrap();

    let cfg_a = EngineConfig {
        agent_seed: Some(0x5eed_cafe_1234),
        ..EngineConfig::default()
    };
    let cfg_b = EngineConfig {
        agent_seed: Some(0x5eed_cafe_9999),
        ..EngineConfig::default()
    };
    let mut eng1 = IbexEngine::new(cfg_a.clone()).unwrap();
    let mut eng2 = IbexEngine::new(cfg_a).unwrap();
    let mut eng3 = IbexEngine::new(cfg_b).unwrap();

    let mut seq1 = Vec::new();
    let mut seq2 = Vec::new();
    let mut seq3 = Vec::new();
    for _ in 0..4 {
        let o1 = eng1.call_stateless(&module, "sample", &[], None).unwrap();
        let o2 = eng2.call_stateless(&module, "sample", &[], None).unwrap();
        let o3 = eng3.call_stateless(&module, "sample", &[], None).unwrap();
        assert!(eng1.last_used_template());
        assert_eq!(o1.entropy_draws, 2);
        assert_eq!(o2.entropy_draws, 2);
        seq1.push(Value::from_bytes(&o1.value_bytes).unwrap());
        seq2.push(Value::from_bytes(&o2.value_bytes).unwrap());
        seq3.push(Value::from_bytes(&o3.value_bytes).unwrap());
    }
    assert_eq!(
        seq1, seq2,
        "identical agent_seed must reproduce Math.random()"
    );
    assert_ne!(seq1, seq3, "distinct agent_seed must diverge");
    assert_ne!(
        seq1[0], seq1[1],
        "subsequent calls must advance SessionCrypto"
    );

    // 2. Top-level Math.random() during module init disqualifies RealmTemplate caching
    //    so each stateless call evaluates fresh with a live SessionCrypto draw.
    let top_mod = compile_module(
        "top_rng.ts",
        r#"
        const boot = Math.random();
        export function readBoot(): number { return boot; }
        "#,
    )
    .unwrap();
    let mut top_eng = IbexEngine::new(EngineConfig {
        agent_seed: Some(42),
        ..EngineConfig::default()
    })
    .unwrap();
    let first = top_eng
        .call_stateless(&top_mod, "readBoot", &[], None)
        .unwrap();
    assert!(!top_eng.last_used_template());
    assert_eq!(top_eng.fresh_fallbacks(), 1);
    assert_eq!(first.entropy_draws, 1);
    let second = top_eng
        .call_stateless(&top_mod, "readBoot", &[], None)
        .unwrap();
    assert!(!top_eng.last_used_template());
    assert_eq!(top_eng.fresh_fallbacks(), 2);
    assert_eq!(second.entropy_draws, 1);
    assert_ne!(
        Value::from_bytes(&first.value_bytes).unwrap(),
        Value::from_bytes(&second.value_bytes).unwrap(),
        "top-level Math.random() must not freeze one constant across stateless calls"
    );
}

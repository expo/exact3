//! LLP 1208 D5 Bar 3, 6, and 8 verification:
//! - Deterministic `.ibc` verifier & VM fuzzer over 2,048 mutated/adversarial payloads (0 panics/UB).
//! - Versioned `.ibc` header + `requires` runtime profile enforcement (`requires ⊆ target_profile`).
//! - Source-mapped JS/TS stack traces preserving file, line, and column frames.
//! - Deterministic Unix-epoch host clock (`Date.now()` / `new Date()`) across Pair C template resets.
//! - Seam semantic parity on getters, mutated shapes, and thrown exceptions.

use exact_js_api::{
    BytecodeFormat, CallSignature, CompiledModule, EngineConfig, JsEngine, RuntimeFault,
};
use exact_js_ibex::{verify_ibc_bytes, IbexEngine};
use exact_js_ibex_compile::compile_module;
use exact_js_value::Shape;
use exact_plan::Value as PlanValue;
use ibex_bc::format::{IBC_MAGIC, IBC_VERSION};
use ibex_bc::{CapManifest, FuncBuild, ModuleBuilder, Opcode, PROFILE_INTL};
use ibex_vm::modules_rt::RuntimeProfile;

fn xorshift64(state: &mut u64) -> u64 {
    let mut x = *state;
    x ^= x << 13;
    x ^= x >> 7;
    x ^= x << 17;
    *state = x;
    x
}

#[test]
fn deterministic_ibc_fuzzer_rejects_2048_mutated_and_adversarial_payloads() {
    let valid = compile_module(
        "seed.ts",
        r#"
        export function run(x: number): number {
            let acc = 0;
            for (let i = 0; i < (x & 7); i++) acc += i * 3 + 1;
            return acc;
        }
        "#,
    )
    .expect("compile seed");
    assert!(verify_ibc_bytes(&valid.bytes).is_ok());

    let mut rng = 0x5eed_cafe_1208_2026u64;
    let mut rejected_header = 0usize;
    let mut executed_safely = 0usize;

    let mut cfg = EngineConfig::default();
    cfg.memory_limit_bytes = 4 * 1024 * 1024;
    cfg.runaway_timeout_ms = 200;

    for iter in 0..2048usize {
        let mutated = match iter % 6 {
            // 0: truncated prefix
            0 => {
                let cut = (xorshift64(&mut rng) as usize) % valid.bytes.len().max(1);
                valid.bytes[..cut].to_vec()
            }
            // 1: single/multi byte flip inside payload
            1 => {
                let mut b = valid.bytes.clone();
                let flips = 1 + (xorshift64(&mut rng) as usize % 6);
                for _ in 0..flips {
                    let pos = (xorshift64(&mut rng) as usize) % b.len();
                    b[pos] ^= 1u8 << (xorshift64(&mut rng) % 8);
                }
                b
            }
            // 2: header field corruption (magic, version, counts, offsets)
            2 => {
                let mut b = valid.bytes.clone();
                let pos = (xorshift64(&mut rng) as usize) % b.len().min(64);
                b[pos] = (xorshift64(&mut rng) & 0xff) as u8;
                b
            }
            // 3: pure random bytes
            3 => {
                let len = (xorshift64(&mut rng) as usize) % 256;
                (0..len)
                    .map(|_| (xorshift64(&mut rng) & 0xff) as u8)
                    .collect()
            }
            // 4: trailing garbage / oversized section lengths
            4 => {
                let mut b = valid.bytes.clone();
                let extra = 1 + (xorshift64(&mut rng) as usize % 32);
                for _ in 0..extra {
                    b.push((xorshift64(&mut rng) & 0xff) as u8);
                }
                if b.len() >= 16 {
                    let off = 8 + ((xorshift64(&mut rng) as usize) % (b.len().min(40) - 8));
                    b[off] = 0xff;
                }
                b
            }
            // 5: bytecode body mutation (after header)
            _ => {
                let mut b = valid.bytes.clone();
                if b.len() > 64 {
                    let pos = 64 + ((xorshift64(&mut rng) as usize) % (b.len() - 64));
                    b[pos] = (xorshift64(&mut rng) & 0xff) as u8;
                }
                b
            }
        };

        if verify_ibc_bytes(&mutated).is_err() {
            rejected_header += 1;
            continue;
        }
        // Passed Stage-1 header verification: run through full VM (lazy function verification +
        // dispatch.c execution) with bounded memory and timeout; must NEVER panic or crash.
        let module = CompiledModule {
            name: "fuzz.ibc".into(),
            format: BytecodeFormat::Ibex,
            bytes: mutated,
        };
        let mut engine = IbexEngine::new(cfg.clone()).expect("engine");
        let _ = engine.call_stateless(&module, "run", &[PlanValue::Number(3.0)], None);
        executed_safely += 1;
    }

    assert!(
        rejected_header > 500,
        "fuzzer must exercise header rejections (got {rejected_header})"
    );
    assert_eq!(
        rejected_header + executed_safely,
        2048,
        "all 2048 fuzz payloads must terminate cleanly without panic"
    );
}

#[test]
fn versioned_ibc_header_and_requires_runtime_profile_enforcement() {
    // 1. Corrupt magic / version -> refused before VM instantiation.
    let valid = compile_module("ver.ts", "export function run(): number { return 7; }")
        .expect("compile ver");
    assert_eq!(&valid.bytes[0..4], &IBC_MAGIC);
    let version = u16::from_le_bytes([valid.bytes[4], valid.bytes[5]]);
    assert_eq!(version, IBC_VERSION);

    let mut bad_magic = valid.bytes.clone();
    bad_magic[0] = b'X';
    assert!(matches!(
        verify_ibc_bytes(&bad_magic),
        Err(RuntimeFault::InvalidBytecode { .. })
    ));

    let mut future_ver = valid.bytes.clone();
    let bumped = IBC_VERSION.wrapping_add(1).to_le_bytes();
    future_ver[4] = bumped[0];
    future_ver[5] = bumped[1];
    assert!(matches!(
        verify_ibc_bytes(&future_ver),
        Err(RuntimeFault::InvalidBytecode { .. })
    ));

    // 2. Build a valid `.ibc` module with `requires = PROFILE_INTL`.
    let mut mb = ModuleBuilder::new();
    let entry_name = mb.intern_string("<entry>");
    mb.set_cap_manifest(CapManifest {
        required_profiles: PROFILE_INTL,
        capabilities: Vec::new(),
    });
    let code = vec![Opcode::RetUndef as u8];
    let fid = mb.add_function(FuncBuild {
        name_str: entry_name,
        num_regs: 1,
        num_params: 0,
        num_upvalues: 0,
        num_ics: 0,
        flags: 0,
        code,
        handlers: Vec::new(),
    });
    mb.set_entry(fid.into());
    let intl_mod = CompiledModule {
        name: "intl_req.ibc".into(),
        format: BytecodeFormat::Ibex,
        bytes: mb.finish(),
    };

    // Core-only VM MUST refuse loading the module BEFORE any bytecode runs.
    let mut core_engine = IbexEngine::new(EngineConfig::default())
        .expect("core engine")
        .with_runtime_profile(RuntimeProfile::CORE);
    let err = core_engine
        .call_stateless(&intl_mod, "run", &[], None)
        .expect_err("core profile must refuse PROFILE_INTL module");
    match err {
        RuntimeFault::InvalidBytecode { detail } => {
            assert!(
                detail.contains("missing runtime profile") && detail.contains("intl"),
                "expected missing intl profile refusal, got: {detail}"
            );
        }
        other => panic!("expected InvalidBytecode profile refusal, got: {other:?}"),
    }

    // Profile with PROFILE_INTL accepts module load (fails only because export `run` is absent).
    let mut intl_engine = IbexEngine::new(EngineConfig::default())
        .expect("intl engine")
        .with_runtime_profile(RuntimeProfile::new(PROFILE_INTL));
    let err2 = intl_engine
        .call_stateless(&intl_mod, "run", &[], None)
        .expect_err("module has no export run");
    assert!(
        !matches!(err2, RuntimeFault::InvalidBytecode { .. }),
        "module must pass profile verification when PROFILE_INTL is enabled; got {err2:?}"
    );
}

#[test]
fn source_mapped_typescript_stack_traces_preserve_file_line_and_col() {
    let ts_src = r#"function innerBoom(label: string): never {
    throw new Error("boom:" + label);
}
function middleStep(x: string): string {
    return innerBoom(x);
}
export function run(x: string): string {
    try {
        return middleStep(x);
    } catch (e: any) {
        return String(e && e.stack ? e.stack : e);
    }
}
"#;
    let module = compile_module("app/logic.ts", ts_src).expect("compile_module");
    let mut engine = IbexEngine::new(EngineConfig::default()).expect("engine");
    let out = engine
        .call_stateless(&module, "run", &[PlanValue::str("disk")], None)
        .expect("call catches and returns stack");
    let decoded = PlanValue::from_bytes(&out.value_bytes).expect("decode reply");
    let stack = decoded.as_str().expect("string stack");
    assert!(
        stack.contains("Error: boom:disk"),
        "missing error message in stack: {stack}"
    );
    assert!(
        stack.contains("innerBoom") && stack.contains("middleStep"),
        "missing function names in stack: {stack}"
    );
    assert!(
        stack.contains("app/logic.ts:2:"),
        "missing source-mapped file:line:col in stack: {stack}"
    );
}

#[test]
fn deterministic_unix_epoch_host_clock_survives_pair_c_template_resets() {
    let module = compile_module(
        "clock.ts",
        r#"
        export function run(): string {
            return Date.now() + "|" + new Date().toISOString();
        }
        "#,
    )
    .expect("compile clock");
    let fixed_ms = 1_700_000_000_000i64; // 2023-11-14T22:13:20.000Z
    let mut engine = IbexEngine::new(EngineConfig::default())
        .expect("engine")
        .with_fixed_now_ms(fixed_ms);

    for _ in 0..5 {
        let out = engine
            .call_stateless(&module, "run", &[], None)
            .expect("clock call");
        assert!(engine.last_used_template());
        let decoded = PlanValue::from_bytes(&out.value_bytes).expect("decode");
        assert_eq!(
            decoded.as_str(),
            Some("1700000000000|2023-11-14T22:13:20.000Z")
        );
    }

    // Advance the deterministic clock and verify the next template-reset call observes it.
    engine.set_fixed_now_ms(Some(fixed_ms + 60_000));
    let out = engine
        .call_stateless(&module, "run", &[], None)
        .expect("advanced clock call");
    assert!(engine.last_used_template());
    let decoded = PlanValue::from_bytes(&out.value_bytes).expect("decode");
    assert_eq!(
        decoded.as_str(),
        Some("1700000060000|2023-11-14T22:14:20.000Z")
    );
}

#[test]
fn seam_parity_getter_exception_and_mutated_shape() {
    let module = compile_module(
        "parity.ts",
        r#"
        export function run(mode: string): any {
            if (mode === "getter_throws") {
                return {
                    get value() {
                        throw new RangeError("getter-boom");
                    }
                };
            }
            const o: any = { a: 1, b: "ok" };
            delete o.a;
            o.c = true;
            o.a = 42;
            return o;
        }
        "#,
    )
    .expect("compile parity");
    let mut engine = IbexEngine::new(EngineConfig::default()).expect("engine");

    // 1. Throwing getter propagates cleanly through ordinary [[Get]] in seam reply encoding.
    let sig = CallSignature {
        args: vec![Shape::String],
        result: Some(Shape::Record(vec![("value".into(), Shape::Number)])),
    };
    let err = engine
        .call_stateless(
            &module,
            "run",
            &[PlanValue::str("getter_throws")],
            Some(&sig),
        )
        .expect_err("throwing getter must propagate error");
    assert!(
        err.to_string().contains("getter-boom"),
        "expected getter exception detail, got: {err}"
    );

    // 2. Dictionary/mutated shape reads match declared fields accurately.
    let mut_sig = CallSignature {
        args: vec![Shape::String],
        result: Some(Shape::Record(vec![
            ("a".into(), Shape::Number),
            ("b".into(), Shape::String),
        ])),
    };
    let out = engine
        .call_stateless(
            &module,
            "run",
            &[PlanValue::str("mutated_shape")],
            Some(&mut_sig),
        )
        .expect("mutated shape read");
    let decoded = PlanValue::from_bytes(&out.value_bytes).expect("decode");
    assert_eq!(
        decoded,
        PlanValue::record(vec![PlanValue::Number(42.0), PlanValue::str("ok")])
    );
}

#[cfg(feature = "intl")]
#[test]
fn intl_postcard_provider_drives_js_intl_formatters_across_pair_c_resets() {
    use exact_js_intl_pack::{pack_base, PackFilter};

    let blob = pack_base(&PackFilter {
        locales: Some(&["en-US", "de-DE"]),
        calendars: Some(&["gregory"]),
    })
    .expect("pack en-US/de-DE icu.postcard");

    let module = compile_module(
        "intl_app.ts",
        r#"
        export function formatAll(amount: number, epochMs: number): string {
            const enNum = new Intl.NumberFormat("en-US", {
                style: "decimal",
                minimumFractionDigits: 2,
                maximumFractionDigits: 2,
            }).format(amount);
            const deNum = new Intl.NumberFormat("de-DE", {
                style: "decimal",
                minimumFractionDigits: 2,
                maximumFractionDigits: 2,
            }).format(amount);
            const dt = new Intl.DateTimeFormat("en-US", {
                dateStyle: "medium",
                timeZone: "UTC",
            }).format(epochMs);
            const plural = new Intl.PluralRules("en-US").select(2);
            const list = new Intl.ListFormat("en-US", { type: "conjunction" })
                .format(["a", "b", "c"]);
            const rel = new Intl.RelativeTimeFormat("en-US", { numeric: "auto" })
                .format(-1, "day");
            return [enNum, deNum, dt, plural, list, rel].join("|");
        }
        "#,
    )
    .expect("compile intl_app.ts");

    let mut engine = IbexEngine::new(EngineConfig::default())
        .expect("engine")
        .with_intl_postcard(&blob)
        .expect("attach icu.postcard");

    for _ in 0..3 {
        let out = engine
            .call_stateless(
                &module,
                "formatAll",
                &[PlanValue::Number(1234.5), PlanValue::Number(0.0)],
                None,
            )
            .expect("intl call");
        assert!(engine.last_used_template());
        let text = PlanValue::from_bytes(&out.value_bytes).expect("decode");
        assert_eq!(
            text.as_str(),
            Some("1,234.50|1.234,50|Jan 1, 1970|other|a, b, and c|yesterday")
        );
    }
}

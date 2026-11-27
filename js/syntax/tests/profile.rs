use exact_js_syntax::{analyze, Mode, Options};
use exact_js_vm_api::BuiltinUnit::*;
fn report(src: &str) -> exact_js_syntax::Analysis {
    analyze(src, Mode::Module, &Options::default()).unwrap()
}
#[test]
fn seeded_refused_forms() {
    for (src, mode, code, slice) in [
        ("with (x) {}", Mode::Module, "e6.with-statement", "with"),
        ("let a=2", Mode::Script, "e6.sloppy-mode", "let a=2"),
        ("import(x)", Mode::Module, "e6.computed-dynamic-import", "x"),
        (
            "window.foo",
            Mode::Module,
            "e6.unguarded-host-global",
            "window",
        ),
        (
            "process.env.X",
            Mode::Module,
            "e6.unguarded-host-global",
            "process",
        ),
        (
            "typeof window === 'undefined' ? window.x : 1",
            Mode::Module,
            "e6.unguarded-host-global",
            "window",
        ),
    ] {
        let errors = analyze(src, mode, &Options::default()).unwrap_err();
        assert!(
            errors
                .iter()
                .any(|e| e.code == code
                    && &src[e.start_offset as usize..e.end_offset as usize] == slice),
            "{errors:?}"
        );
    }
    for src in [
        "delete x",
        "function f(x,x){}",
        "let x=010",
        "eval=1",
        "arguments=2",
        "arguments.callee",
        "Function.prototype.caller",
    ] {
        assert!(
            analyze(src, Mode::Module, &Options::default()).is_err(),
            "{src}"
        );
    }
    analyze("'use strict'; let a=2", Mode::Script, &Options::default()).unwrap();
}
#[test]
fn stand_in_admission_fixtures() {
    let r =
        report("let fast; try { fast = new Function('x', 'return x'); } catch { fast = x => x; }");
    assert_eq!(r.eval_sites.len(), 1);
    for src in [
        "const k=globalThis[Symbol.for('effect/GlobalValue')] ??= {}",
        "typeof window !== 'undefined' ? window.x : 1",
        "typeof document !== 'undefined' && document.createElement",
        "'process' in globalThis",
        "if (globalThis.Deno != null) Deno.version",
        "if(Boolean(globalThis.Bun)) Bun.version",
        "if(globalThis.window !== undefined) window.x",
        "function f(process){return process.env}",
        "import('module.js')",
    ] {
        report(src);
    }
}
#[test]
fn seeded_builtin_witnesses() {
    for (src, mask) in [
        ("export const n=1+2", 0),
        ("globalThis[Symbol.for('k')]", 0),
        ("'abc'.match('b')", RegExp as u32),
        ("new Uint8Array(8)", TypedArrays as u32),
        ("obj[key]('b')", RegExp as u32 | Normalize as u32),
        ("obj[1]()", 0),
        ("globalThis[key]", 510),
        (
            "(/a/); 1n; Proxy; Intl; WeakRef; structuredClone",
            2 | 32 | 8 | 16 | 64 | 256,
        ),
    ] {
        assert_eq!(report(src).required_units, Core as u32 | mask, "{src}");
    }
}

#[test]
fn seeded_guard_boundaries() {
    for src in [
        "typeof window !== 'undefined' ? 1 : window.x",
        "if (globalThis.window !== null) window.x",
        "if (globalThis.window == null) window.x",
        "function f(Boolean){if(Boolean(globalThis.window)) window.x}",
        "if(typeof process !== 'undefined') document.x",
        "function f(globalThis){if('document' in globalThis) document.x}",
        "arguments['callee']",
        "Function['prototype']['caller']",
    ] {
        assert!(
            analyze(src, Mode::Module, &Options::default()).is_err(),
            "{src}"
        )
    }
    for src in [
        "if(typeof window === 'undefined'){}else{window.x}",
        "if('process' in globalThis && typeof document !== 'undefined'){process.x;document.y}",
        "let f=window=>window.x",
        "function f(){let process={};return process.env}",
    ] {
        report(src);
    }
}
#[test]
fn seeded_manifest_and_computed_keys() {
    let opts = Options {
        declared_locales: true,
        computed_global_units: Some(WeakRef as u32),
        byte_host_ops: vec!["readBytes".into()],
    };
    for (src, units) in [
        ("readBytes()", TypedArrays as u32),
        ("'a'.localeCompare('b')", Intl as u32),
        ("globalThis[s]", WeakRef as u32),
        ("function f(RegExp){return RegExp}", 0),
        ("const {match:m}=obj", RegExp as u32),
        ("const {WeakRef:w}=globalThis", WeakRef as u32),
        ("const s=Symbol.for('s');globalThis[s]", 0),
        (
            "(obj[key])()",
            RegExp as u32 | Normalize as u32 | Intl as u32,
        ),
    ] {
        assert_eq!(
            analyze(src, Mode::Module, &opts).unwrap().required_units,
            Core as u32 | units,
            "{src}"
        );
    }
    assert_eq!(report("'a'.localeCompare('b')").required_units, Core as u32);
}

#[test]
fn seeded_refused_forms_module_early_error() {
    let negative = include_str!("fixtures/strict-duplicate-parameter.js");
    assert!(analyze(negative, Mode::Module, &Options::default())
        .unwrap_err()
        .iter()
        .any(|e| e.code == "e6.syntax"));
    report(include_str!("fixtures/strict-host-probe.js"));
}
#[test]
fn seeded_owned_hir_spans() {
    use exact_js_syntax::{
        hir::{ExprKind, StmtKind},
        parse,
    };
    let source = "type N=number; export const n:N=(42 as N);";
    let m = parse(source, Mode::TypeScript, &Options::default()).unwrap();
    let StmtKind::Decl(ds, _) = &m.body[1].kind else {
        panic!("expected a value declaration")
    };
    let init = ds[0].1.as_ref().unwrap();
    assert_eq!(
        &source[init.span.start as usize..init.span.end as usize],
        "(42 as N)"
    );
    assert!(matches!(init.kind, ExprKind::Number(42.)));
    let s = include_str!("fixtures/strict-host-probe.js")
        .replace("typeof window !== \"undefined\"", "true");
    assert_eq!(
        analyze(&s, Mode::Module, &Options::default()).unwrap_err()[0].code,
        "e6.unguarded-host-global"
    );
}

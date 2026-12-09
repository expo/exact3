//! LLP 1229.005 Slice C W1 gate tests for full-stack Slate v1 front-end,
//! value domain, control flow, lexical scope, `with style(...)`, typed colors,
//! multi-module canonical paths, and `O(N)` provenance (`D1`–`D5`).

use contract::{compile, compile_path, compile_path_advised, compile_path_for_build, CompileError};
use exact_plan::{Opcode, Plan, TypeKind};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};

fn temp_dir(tag: &str) -> PathBuf {
    static SEQ: AtomicUsize = AtomicUsize::new(0);
    let n = SEQ.fetch_add(1, Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!(
        "exact-llp1229-005-cli-{}-{tag}-{n}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn write_files(root: &Path, files: &[(&str, &str)]) {
    for (rel, content) in files {
        let p = root.join(rel);
        if let Some(parent) = p.parent() {
            std::fs::create_dir_all(parent).unwrap();
        }
        std::fs::write(&p, content).unwrap();
    }
}

fn compile_slate_dir(tag: &str, files: &[(&str, &str)], entry: &str) -> Result<Plan, CompileError> {
    let dir = temp_dir(tag);
    write_files(&dir, files);
    let res = compile_path(&dir.join(entry));
    let _ = std::fs::remove_dir_all(&dir);
    res
}

fn has_opcode(plan: &Plan, want: Opcode) -> bool {
    let mut reader = exact_plan::bytes::Reader::new(&plan.code);
    while reader.position() < plan.code.len() {
        let Some(op) = reader.u8().ok().and_then(Opcode::from_wire) else {
            break;
        };
        if op == want {
            return true;
        }
        for operand in op.operands() {
            let ok = match operand {
                exact_plan::Operand::U8 | exact_plan::Operand::Enum(_) => reader.u8().is_ok(),
                exact_plan::Operand::U16 => reader.u16().is_ok(),
                exact_plan::Operand::U32
                | exact_plan::Operand::Str
                | exact_plan::Operand::Idx(_) => reader.u32().is_ok(),
                exact_plan::Operand::F64 => reader.f64().is_ok(),
            };
            if !ok {
                break;
            }
        }
    }
    false
}

const SLATE_APP_JSON: &str =
    r#"{"app":{"id":"com.exact.test","name":"Test"},"contractEdition":"slate-1"}"#;

#[test]
fn llp1229_005_s1_full_stack_value_domain_editions_and_build_hello() {
    // 1. Full-stack `state n: int = 2.5` fails compile (float != int, no silent erasure).
    let float_into_int = r#"source ping() -> int:
  url "https://example.test/api/ping"
component App:
  load p: int = ping() else 0
  state n: int = 2.5
  view:
    text("{n + p}")
"#;
    let err = compile_slate_dir(
        "s1-float-int",
        &[
            ("app.json", SLATE_APP_JSON),
            ("app.contract", float_into_int),
        ],
        "app.contract",
    )
    .expect_err("float literal into int state must fail on full-stack");
    assert!(
        err.message.contains("int") || err.message.contains("float"),
        "expected int/float mismatch, got: {err:?}"
    );

    // 2. Full-stack `string.length` refused (`H018`) while `.scalars` compiles cleanly.
    let bare_str_len = r#"source ping() -> string:
  url "https://example.test/api/ping"
component App:
  load p: string = ping() else ""
  state draft = "🔥"
  derive n = draft.length
  view:
    text("{p} {n}")
"#;
    let err = compile_slate_dir(
        "s1-str-len",
        &[("app.json", SLATE_APP_JSON), ("app.contract", bare_str_len)],
        "app.contract",
    )
    .expect_err("bare string.length must fail H018 on full-stack");
    assert!(
        err.message.contains("scalars") || err.id == "H018",
        "expected H018/scalars hint, got: {err:?}"
    );

    let scalars_ok = bare_str_len.replace("draft.length", "draft.scalars");
    let plan = compile_slate_dir(
        "s1-str-scalars",
        &[("app.json", SLATE_APP_JSON), ("app.contract", &scalars_ok)],
        "app.contract",
    )
    .expect("string.scalars must compile on full-stack");
    assert!(plan.types.iter().any(|t| t.kind == TypeKind::Int));

    // 3. Strict `(brand, carrier)` equality: `Id<Note, int> == Id<Note, string>` fails compile.
    let cross_carrier = r#"source ping() -> int:
  url "https://example.test/api/ping"
type Note = {
  id: Id<Note, int>,
  name: string,
}
component App:
  load p: int = ping() else 0
  state a: Id<Note, int> = parseId<Note, int>(1)
  state b: Id<Note, string> = parseId<Note, string>("1")
  derive eq = a == b
  view:
    text("{p} {eq}")
"#;
    compile_slate_dir(
        "s1-id-carrier",
        &[
            ("app.json", SLATE_APP_JSON),
            ("app.contract", cross_carrier),
        ],
        "app.contract",
    )
    .expect_err("Id<Note, int> == Id<Note, string> must fail compile");

    // 4. Out-of-range integer literal (`2^53`) fails compile.
    let overflow_lit = r#"source ping() -> int:
  url "https://example.test/api/ping"
component App:
  load p: int = ping() else 0
  state big = 9007199254740992
  view:
    text("{p} {big}")
"#;
    compile_slate_dir(
        "s1-i53-lit",
        &[("app.json", SLATE_APP_JSON), ("app.contract", overflow_lit)],
        "app.contract",
    )
    .expect_err("integer literal 2^53 must fail compile");

    // 5. Full-stack Slate string `<` lowers to `Opcode::StringScalarCompare`.
    let str_cmp = r#"source ping() -> string:
  url "https://example.test/api/ping"
component App:
  load p: string = ping() else ""
  derive lt = p < "z"
  view:
    text("{lt}")
"#;
    let plan = compile_slate_dir(
        "s1-str-cmp",
        &[("app.json", SLATE_APP_JSON), ("app.contract", str_cmp)],
        "app.contract",
    )
    .expect("Slate string comparison must compile");
    assert!(
        has_opcode(&plan, Opcode::StringScalarCompare),
        "Slate string `<` must lower to StringScalarCompare"
    );

    // 6. Mixed legacy + Slate editions fail compile (`P11`).
    let err = compile_slate_dir(
        "s1-mixed-ed",
        &[
            ("app.json", SLATE_APP_JSON),
            (
                "app.contract",
                "use Legacy from \"./legacy.contract\"\ncomponent App:\n  view:\n    Legacy()\n",
            ),
            (
                "legacy.contract",
                "component Legacy\n  view\n    text \"old\"\n",
            ),
        ],
        "app.contract",
    )
    .expect_err("importing legacy contract from Slate must fail P11");
    assert_eq!(err.id, "slate-mixed-edition", "got: {err:?}");

    // 7. `contract build` (`compile_path_advised` + `compile_path_for_build`) shares
    //    `dispatch_path` with `compile_path` on `apps/hello/app.contract` (`<= 249 B`,
    //    `header_mask & 0x40 == 0`, unchanged core `FORMAT_DIGEST`).
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let hello_path = root.join("apps/hello/app.contract");
    let direct = compile_path(&hello_path).expect("compile_path apps/hello");
    let advised = compile_path_advised(&hello_path, false, contract_lower::Profile::Web);
    let (advised_plan, _) = advised.compiled.0.expect("compile_path_advised apps/hello");
    let for_build = compile_path_for_build(&hello_path, contract_lower::Profile::Web, None)
        .expect("preflight apps/hello");
    let (build_plan, _) = for_build
        .compiled
        .0
        .expect("compile_path_for_build apps/hello");
    let direct_bytes = direct.encode();
    let advised_bytes = advised_plan.encode();
    let build_bytes = build_plan.encode();
    assert_eq!(
        direct_bytes, advised_bytes,
        "advised must match compile_path"
    );
    assert_eq!(
        direct_bytes, build_bytes,
        "for_build must match compile_path"
    );
    assert!(
        direct_bytes.len() <= 249,
        "apps/hello plan must stay <= 249 B, got {} B",
        direct_bytes.len()
    );
    let mask_idx = 28 + direct.app_id.len();
    assert_eq!(
        direct_bytes[mask_idx] & exact_plan::HEADER_EXT_FEATURES,
        0,
        "apps/hello must not set HEADER_EXT_FEATURES bit 6"
    );

    // 8. Legacy `number` fixture stays green with `TypeKind::Number`.
    let legacy_plan = compile("component App\n  state n = 1.5\n  view\n    text n.toString()\n")
        .expect("legacy number fixture must stay green");
    assert!(legacy_plan.types.iter().any(|t| t.kind == TypeKind::Number));
}

#[test]
fn llp1229_005_s3_return_abort_mount_persist_and_fail_closed() {
    // 1. Action `return` emits `StoreLocal` and `abort` emits `AbortTurn`; action without
    //    `return` emits zero `StoreLocal` instructions.
    let ctrl_flow = r#"source ping() -> int:
  url "https://example.test/api/ping"
component App:
  load p: int = ping() else 0
  state n = 0
  state tail = 0
  def helper:
    n = 1
    return
    n = 99
  def caller:
    helper()
    tail = 1
  def bail:
    n = 2
    abort
  view:
    column:
      text("{n + tail + p}")
      button("Call", press=caller)
      button("Bail", press=bail)
"#;
    let plan = compile_slate_dir(
        "s3-ctrl-flow",
        &[("app.json", SLATE_APP_JSON), ("app.contract", ctrl_flow)],
        "app.contract",
    )
    .expect("return and abort in actions must compile");
    assert!(
        has_opcode(&plan, Opcode::StoreLocal),
        "return needs StoreLocal"
    );
    assert!(
        has_opcode(&plan, Opcode::AbortTurn),
        "abort needs AbortTurn"
    );

    // Action without `return` emits zero `StoreLocal` ops.
    let no_return = r#"source ping() -> int:
  url "https://example.test/api/ping"
component App:
  load p: int = ping() else 0
  state n = 0
  def inc:
    n = n + 1
  view:
    button("{n + p}", press=inc)
"#;
    let plan_no_ret = compile_slate_dir(
        "s3-no-ret",
        &[("app.json", SLATE_APP_JSON), ("app.contract", no_return)],
        "app.contract",
    )
    .expect("simple action must compile");
    assert!(
        !has_opcode(&plan_no_ret, Opcode::StoreLocal),
        "action without return must emit zero StoreLocal ops"
    );

    // 2. `abort` inside pure `fn` fails compile.
    let abort_in_fn = r#"source ping() -> int:
  url "https://example.test/api/ping"
fn bad(x: int) -> int:
  abort
  return x
component App:
  load p: int = ping() else 0
  view:
    text("{bad(p)}")
"#;
    compile_slate_dir(
        "s3-abort-fn",
        &[("app.json", SLATE_APP_JSON), ("app.contract", abort_in_fn)],
        "app.contract",
    )
    .expect_err("abort in pure fn must fail compile");

    // 3. `on mount:` lowers into `mount_hooks` (64 hooks pass, 65 hooks fail).
    let mut hooks_64 = String::from(
        "source ping() -> int:\n  url \"https://example.test/api/ping\"\ncomponent App:\n  load p: int = ping() else 0\n  state n = 0\n",
    );
    for _ in 0..64 {
        hooks_64.push_str("  on mount:\n    n = n + 1\n");
    }
    hooks_64.push_str("  view:\n    text(\"{n + p}\")\n");
    let plan_64 = compile_slate_dir(
        "s3-mount-64",
        &[("app.json", SLATE_APP_JSON), ("app.contract", &hooks_64)],
        "app.contract",
    )
    .expect("64 mount hooks must compile");
    assert_eq!(plan_64.mount_hooks.len(), 64);

    let hooks_65 = hooks_64.replacen("  view:", "  on mount:\n    n = n + 1\n  view:", 1);
    compile_slate_dir(
        "s3-mount-65",
        &[("app.json", SLATE_APP_JSON), ("app.contract", &hooks_65)],
        "app.contract",
    )
    .expect_err("65 mount hooks must fail compile");

    // 4. `persist x key="k": int = 0` populates `persist_keys`; duplicate key fails.
    let persist_ok = r#"source ping() -> int:
  url "https://example.test/api/ping"
component App:
  load p: int = ping() else 0
  persist themeMode key="app.theme": string = "light"
  view:
    text("{themeMode} {p}")
"#;
    let plan_p = compile_slate_dir(
        "s3-persist-ok",
        &[("app.json", SLATE_APP_JSON), ("app.contract", persist_ok)],
        "app.contract",
    )
    .expect("persist with explicit key must compile");
    assert_eq!(plan_p.persist_keys.len(), 1);
    assert_eq!(plan_p.str(plan_p.persist_keys[0].key), "app.theme");

    let persist_dup = r#"source ping() -> int:
  url "https://example.test/api/ping"
component App:
  load p: int = ping() else 0
  persist a key="dup": int = 0
  persist b key="dup": int = 1
  view:
    text("{a + b + p}")
"#;
    compile_slate_dir(
        "s3-persist-dup",
        &[("app.json", SLATE_APP_JSON), ("app.contract", persist_dup)],
        "app.contract",
    )
    .expect_err("duplicate persist keys must fail compile");

    // 5. Fail-closed checks: unknown `start`, wrong-arity `start`, duplicate `on`,
    //    `optimistic:`, `on s.sent`, mixed string+tag sum, dual `#a(id="b")`.
    let fail_cases: &[(&str, &str)] = &[
        (
            "unknown-start",
            "source go() -> int:\n  url \"https://example.test/go\"\ncomponent App:\n  def run:\n    start nope()\n  view:\n    button(\"Go\", press=run)\n",
        ),
        (
            "wrong-arity-start",
            "source go(x: int) -> int:\n  url \"https://example.test/go\"\ncomponent App:\n  send s(x: int): int = go(x)\n  def run:\n    start s(1, 2)\n  view:\n    button(\"Go\", press=run)\n",
        ),
        (
            "dup-on-ok",
            "source go() -> int:\n  url \"https://example.test/go\"\ncomponent App:\n  send s(): int = go()\n  on s.ok:\n    noop()\n  on s.ok:\n    noop()\n  view:\n    text(\"x\")\n",
        ),
        (
            "optimistic-refused",
            "source go() -> int:\n  url \"https://example.test/go\"\ncomponent App:\n  state n = 0\n  send s(): int = go()\n    optimistic:\n      n = 1\n  view:\n    text(\"{n}\")\n",
        ),
        (
            "on-sent-refused",
            "source go() -> int:\n  url \"https://example.test/go\"\ncomponent App:\n  state n = 0\n  send s(): int = go()\n  on s.sent:\n    n = 1\n  view:\n    text(\"{n}\")\n",
        ),
        (
            "mixed-sum-refused",
            "source ping() -> int:\n  url \"https://example.test/p\"\ntype Bad = \"a\" | Tag(x: int)\ncomponent App:\n  load p: int = ping() else 0\n  view:\n    text(\"{p}\")\n",
        ),
        (
            "dual-anchor-id",
            "source ping() -> int:\n  url \"https://example.test/p\"\ncomponent App:\n  load p: int = ping() else 0\n  view:\n    dialog#a(id=\"b\"):\n      text(\"{p}\")\n",
        ),
    ];
    for (name, src) in fail_cases {
        let res = compile_slate_dir(
            &format!("s3-{name}"),
            &[("app.json", SLATE_APP_JSON), ("app.contract", src)],
            "app.contract",
        );
        assert!(res.is_err(), "expected `{name}` to fail compile, got Ok");
    }
}

#[test]
fn llp1229_005_s4_lexical_shadowing_with_style_and_light_dark() {
    // 1. Lexical shadowing across `for`/`let`/`if let` prevents rewriting `items.pending` to
    //    `ResourcePhase` when shadowed by a record binding having a `.pending` field.
    let shadowed = r#"type Item = {
  id: string,
  pending: bool,
}
source fetchItems() -> Item[]:
  url "https://example.test/api/items"
component App:
  load items: Item[] = fetchItems() else empty()
  view:
    column:
      for items in items key=items.id:
        text("{items.pending}")
"#;
    let plan = compile_slate_dir(
        "s4-shadow-for",
        &[("app.json", SLATE_APP_JSON), ("app.contract", shadowed)],
        "app.contract",
    )
    .expect("shadowed for-item named `items` with `.pending` field must compile");
    assert!(
        !has_opcode(&plan, Opcode::ResourcePhase),
        "shadowed `items.pending` must read record field, not ResourcePhase"
    );

    // 2. `with style(color=#f00): view(color=#00f): text("x")` emits 0 wrapper nodes and
    //    grandchild `text` gets `#00f` (nearest-ancestor wins).
    let ws = r#"source ping() -> string:
  url "https://example.test/api/ping"
component App:
  load p: string = ping() else "x"
  view:
    with style(color=#f00):
      view(color=#00f):
        text(p)
"#;
    let ws_plan = compile_slate_dir(
        "s4-with-style",
        &[("app.json", SLATE_APP_JSON), ("app.contract", ws)],
        "app.contract",
    )
    .expect("with style nearest-ancestor must compile");
    assert_eq!(
        ws_plan.nodes.len(),
        2,
        "with style must synthesize 0 wrapper nodes (only view + text)"
    );
    let text_node = ws_plan.node(exact_plan::NodesId(1));
    let color_id = exact_kernel::StyleId::TextColor as u16;
    let has_color_binding = text_node.bindings.iter().any(|b| {
        let row = ws_plan.binding(b);
        row.kind == exact_plan::BindingKind::Style && row.id == color_id
    });
    // Either `text` inherits `#00f` explicitly from the overridden ancestor or gets `#00f`
    // (never `#f00`!). Verify `#f00` is NOT in the text node's bindings!
    let mut text_has_red = false;
    for b in text_node.bindings.iter() {
        let row = ws_plan.binding(b);
        if row.kind == exact_plan::BindingKind::Style && row.id == color_id {
            let slice = ws_plan.code(row.expr);
            let mut r = exact_plan::bytes::Reader::new(slice);
            if r.u8().ok().and_then(Opcode::from_wire) == Some(Opcode::Str) {
                if let Ok(sid) = r.u32() {
                    let s = ws_plan.str(exact_plan::StrId(sid));
                    if s.contains("f00") || s.contains("255, 0, 0") {
                        text_has_red = true;
                    }
                }
            }
        }
    }
    assert!(
        has_color_binding,
        "text node should carry nearest-ancestor color"
    );
    assert!(
        !text_has_red,
        "grandchild text must inherit #00f, never #f00"
    );

    // Non-inherited prop in `with style(padding=8)` fails compile (`H019`).
    let bad_ws = r#"source ping() -> string:
  url "https://example.test/api/ping"
component App:
  load p: string = ping() else "x"
  view:
    with style(padding=8):
      text(p)
"#;
    compile_slate_dir(
        "s4-with-style-bad",
        &[("app.json", SLATE_APP_JSON), ("app.contract", bad_ws)],
        "app.contract",
    )
    .expect_err("non-inherited prop `padding` in with style must fail");

    // 3. Parenthesized style color and typed `light-dark(#bad, #fff)` compile cleanly,
    //    while invalid hex, non-color arg, and quoted `"light-dark(...)"` fail compile.
    let color_ok = r#"source ping() -> bool:
  url "https://example.test/api/ping"
component App:
  load cond: bool = ping() else false
  view:
    column(background-color=light-dark(#bad, #fff)):
      text("hi", color=(cond ? (#2e7d52) : #1a2b22))
"#;
    compile_slate_dir(
        "s4-color-ok",
        &[("app.json", SLATE_APP_JSON), ("app.contract", color_ok)],
        "app.contract",
    )
    .expect("parenthesized style color and typed light-dark(#bad, #fff) must compile");

    for (tag, expr) in [
        ("bad-hex-2", "light-dark(#12, #fff)"),
        ("bad-hex-g", "light-dark(#ggg, #fff)"),
        ("bad-int", "light-dark(1, #fff)"),
        ("quoted", "\"light-dark(#111, #fff)\""),
    ] {
        let bad_src = format!(
            "source ping() -> int:\n  url \"https://example.test/api/ping\"\ncomponent App:\n  load p: int = ping() else 0\n  view:\n    text(\"{{p}}\", color={expr})\n"
        );
        compile_slate_dir(
            &format!("s4-ld-{tag}"),
            &[("app.json", SLATE_APP_JSON), ("app.contract", &bad_src)],
            "app.contract",
        )
        .expect_err(&format!("light-dark case `{tag}` must fail compile"));
    }
}

#[test]
fn llp1229_005_s5_multimodule_origins_manifest_and_start_forms() {
    // 1. Entry importing a full-stack-only child (`style` / `provide`) selects full-stack cleanly.
    let plan = compile_slate_dir(
        "s5-dag-dispatch",
        &[
            ("app.json", SLATE_APP_JSON),
            (
                "app.contract",
                "use Child from \"./child.contract\"\ncomponent App:\n  view:\n    Child()\n",
            ),
            (
                "child.contract",
                "style Card:\n  padding=8\ncomponent Child:\n  view:\n    column(class=Card):\n      text(\"ok\")\n",
            ),
        ],
        "app.contract",
    )
    .expect("entry importing full-stack child must select full-stack and compile");
    assert!(!plan.nodes.is_empty());

    // 2. Two subdirs each importing `./parts.contract` with multibyte UTF-8 text resolve
    //    distinctly and report an error in the 2nd file at its exact path/line/col.
    let err = compile_slate_dir(
        "s5-two-parts",
        &[
            ("app.json", SLATE_APP_JSON),
            (
                "app.contract",
                "use A from \"./sub1/a.contract\"\nuse B from \"./sub2/b.contract\"\ncomponent App:\n  view:\n    column:\n      A()\n      B()\n",
            ),
            (
                "sub1/a.contract",
                "use P1 from \"./parts.contract\"\ncomponent A:\n  view:\n    P1()\n",
            ),
            (
                "sub1/parts.contract",
                "component P1:\n  view:\n    text(\"🔥 café\")\n",
            ),
            (
                "sub2/b.contract",
                "use P2 from \"./parts.contract\"\ncomponent B:\n  view:\n    P2()\n",
            ),
            (
                "sub2/parts.contract",
                "component P2:\n  state label = \"🔥 café\"\n  state bad: int = 2.5\n  view:\n    text(label)\n",
            ),
        ],
        "app.contract",
    )
    .expect_err("type error in sub2/parts.contract must fail compile");
    let file_str = err
        .file
        .as_ref()
        .map(|p| p.to_string_lossy().replace('\\', "/"))
        .unwrap_or_default();
    assert!(
        file_str.ends_with("sub2/parts.contract"),
        "expected error attributed to sub2/parts.contract, got: {err:?}"
    );
    assert_eq!(
        err.span.line, 3,
        "expected line 3 in sub2/parts.contract, got: {err:?}"
    );

    // 3. Duplicated identifier on one line attributes diagnostic on 2nd occurrence to its
    //    exact column (`O(N)` OriginTable, D5.2).
    let dup_line = "source ping() -> int:\n  url \"https://example.test/api/ping\"\nfn pair(a: int, b: string) -> int = a\ncomponent App:\n  load p: int = ping() else 0\n  state x = 1\n  derive out = pair(x, x)\n  view:\n    text(\"{out + p}\")\n";
    let err = compile_slate_dir(
        "s5-dup-col",
        &[("app.json", SLATE_APP_JSON), ("app.contract", dup_line)],
        "app.contract",
    )
    .expect_err("2nd `x` in `pair(x, x)` must fail type check");
    assert_eq!(err.span.line, 7, "expected line 7, got: {err:?}");
    // `  derive out = pair(x, x)` -> 1st `x` is col 21, 2nd `x` is col 24.
    assert_eq!(
        err.span.col, 24,
        "2nd occurrence of `x` must map to exact col 24 (not 21), got: {err:?}"
    );

    // 4. Malformed `app.json` fails compile even beside `// slate`.
    let err = compile_slate_dir(
        "s5-bad-json",
        &[
            ("app.json", "{ malformed json"),
            (
                "app.contract",
                "// slate\ncomponent App:\n  view:\n    text(\"hi\")\n",
            ),
        ],
        "app.contract",
    )
    .expect_err("malformed app.json must fail even beside `// slate`");
    assert!(
        err.id.contains("manifest") || err.message.contains("app.json"),
        "expected manifest error, got: {err:?}"
    );

    // 5. Wrong `start` form, wrong-result polymorphic source, keyless `for` on shadowed
    //    collection, retired fields, and cap bounds (`D2.1`/`D5.3`).
    let bad_forms: &[(&str, &str)] = &[
        (
            "bound-with-eq",
            "source go() -> int:\n  url \"https://example.test/go\"\ncomponent App:\n  send s(): int = go()\n  def run:\n    start s = go()\n  view:\n    button(\"Go\", press=run)\n",
        ),
        (
            "unbound-without-eq",
            "source go() -> int:\n  url \"https://example.test/go\"\ncomponent App:\n  send s: int\n  def run:\n    start s()\n  view:\n    button(\"Go\", press=run)\n",
        ),
        (
            "poly-wrong-ret",
            "source go() -> string:\n  url \"https://example.test/go\"\ncomponent App:\n  send s: int\n  def run:\n    start s = go()\n  view:\n    button(\"Go\", press=run)\n",
        ),
        (
            "shadowed-collection-keyless-for",
            "type Row = {\n  id: string,\n}\ncollection rows: Row key id origin\ncomponent App:\n  state rows: Row[] = empty()\n  view:\n    column:\n      for r in rows:\n        text(r.id)\n",
        ),
        (
            "retired-load-ok",
            "source ping() -> int:\n  url \"https://example.test/p\"\ncomponent App:\n  load p: int = ping() else 0\n  view:\n    text(\"{p.ok}\")\n",
        ),
        (
            "retired-load-value",
            "source ping() -> int:\n  url \"https://example.test/p\"\ncomponent App:\n  load p: int = ping() else 0\n  view:\n    text(\"{p.value}\")\n",
        ),
        (
            "retired-send-atCapacity",
            "source go() -> int:\n  url \"https://example.test/g\"\ncomponent App:\n  send s(): int = go()\n  view:\n    text(\"{s.atCapacity}\")\n",
        ),
        (
            "queue-cap-17",
            "source go() -> int:\n  url \"https://example.test/g\"\ncomponent App:\n  send s(): int = go() queue(cap=17)\n  view:\n    text(\"x\")\n",
        ),
        (
            "queue-cap-256",
            "source go() -> int:\n  url \"https://example.test/g\"\ncomponent App:\n  send s(): int = go() queue(cap=256)\n  view:\n    text(\"x\")\n",
        ),
        (
            "parallel-cap-65",
            "source go() -> int:\n  url \"https://example.test/g\"\ncomponent App:\n  send s(): int = go() parallel(cap=65)\n  view:\n    text(\"x\")\n",
        ),
    ];
    for (name, src) in bad_forms {
        let res = compile_slate_dir(
            &format!("s5-{name}"),
            &[("app.json", SLATE_APP_JSON), ("app.contract", src)],
            "app.contract",
        );
        assert!(res.is_err(), "expected `{name}` to fail compile, got Ok");
    }

    // Valid upper-bound caps (`queue(cap=16)` and `parallel(cap=64)`) compile cleanly and
    // emit `mutation_policies` rows with `mutations.then == None`.
    let caps_ok = r#"source go() -> int:
  url "https://example.test/api/go"
component App:
  send q(): int = go() queue(cap=16)
  send p(): int = go() parallel(cap=64)
  def run:
    start q()
    start p()
  view:
    button("Go", press=run, disabled=q.at_capacity || p.at_capacity)
"#;
    let plan_caps = compile_slate_dir(
        "s5-caps-ok",
        &[("app.json", SLATE_APP_JSON), ("app.contract", caps_ok)],
        "app.contract",
    )
    .expect("queue(cap=16) and parallel(cap=64) must compile");
    assert_eq!(plan_caps.mutation_policies.len(), 2);
    assert!(plan_caps.mutations.iter().all(|m| m.then.is_none()));
    assert!(has_opcode(&plan_caps, Opcode::MutationPhase));
}

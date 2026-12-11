//! `contract rust` (LLP 1054.000 R4): a struct per shape, its fields in
//! declaration order, converting to and from the runner's positional record.

const CONTRACT: &str = r#"
type Author = {
  handle: string,
  displayName: string,
}

type Post = {
  text: string,
  type: string,
  likeCount: number,
  liked: bool,
  author: Author,
  tags: string[],
  reply: Author?,
}

component App:
  resource posts = feed() as shape Post[]
  view:
    text `${posts.length}`
"#;

#[test]
fn a_struct_per_shape_in_declaration_order() {
    let rust = contract::rust(&contract::compile(CONTRACT).unwrap(), &Default::default()).unwrap();
    let post = &rust[rust.find("pub struct Post {").unwrap()..];
    let post = &post[..post.find('}').unwrap()];
    let fields: Vec<&str> = post.lines().skip(1).map(str::trim).collect();
    assert_eq!(
        fields,
        [
            "pub text: ::std::string::String,",
            "pub r#type: ::std::string::String,",
            "pub like_count: ::core::primitive::f64,",
            "pub liked: ::core::primitive::bool,",
            "pub author: Author,",
            "pub tags: ::std::vec::Vec<::std::string::String>,",
            "pub reply: ::core::option::Option<Author>,",
        ]
    );
    assert!(rust.contains(
        "pub struct Author {\n    pub handle: ::std::string::String,\n    pub display_name: ::std::string::String,\n}"
    ));
    // The record is written in that order, and read back field by field.
    let to = &rust[rust.find("impl ContractValue for Post").unwrap()..];
    let order: Vec<usize> = [
        "self.text",
        "self.r#type",
        "self.like_count",
        "self.liked",
        "self.author",
        "self.tags",
        "self.reply",
    ]
    .iter()
    .map(|f| to.find(f).unwrap())
    .collect();
    assert!(order.windows(2).all(|w| w[0] < w[1]), "{order:?}");
    assert!(to.contains("like_count: ContractValue::from_value(&fields[2])?,"));
}

#[test]
fn a_shape_may_take_a_name_rust_predefines() {
    // Each struct shadows the prelude's name in the module it is included
    // into, so the generated code spells Rust's own by its path.
    let source = "type Option = {\n  values: string[],\n  result: Result?,\n}\ntype Result = {\n  all: Vec[],\n}\ntype Vec = {\n  first: String?,\n}\ntype String = {\n  count: number,\n}\ntype From = {\n  flag: bool,\n}\ntype str = {\n  x: number,\n}\ncomponent App:\n  state row = Option(values=[], result=none)\n  view:\n    text \"x\"\n";
    let rust = contract::rust(&contract::compile(source).unwrap(), &Default::default()).unwrap();
    for name in ["Option", "Result", "Vec", "String", "From", "str"] {
        assert!(rust.contains(&format!("pub struct {name} {{")), "{name}");
    }
    assert!(rust.contains(
        "pub struct Option {\n    pub values: ::std::vec::Vec<::std::string::String>,\n    pub result: ::core::option::Option<Result>,\n}"
    ));
    assert!(rust.contains("pub all: ::std::vec::Vec<Vec>,"));
    assert!(rust.contains("pub first: ::core::option::Option<String>,"));
    // No struct here is generic and none is a trait: a bare generic or
    // trait use of these names would mean the shape, and not compile.
    for bare in [
        "Option<",
        "Result<",
        "Vec<",
        "From<",
        "TryFrom<",
        "Sized",
        "&'static str",
    ] {
        let unqualified = rust
            .match_indices(bare)
            .filter(|(at, _)| !rust[..*at].ends_with(|c: char| c == ':' || c.is_alphanumeric()))
            .count();
        assert_eq!(unqualified, 0, "bare `{bare}` in:\n{rust}");
    }
    let source = "type ContractValue = {\n  x: number,\n}\ncomponent App:\n  state row = ContractValue(x=1)\n  view:\n    text \"x\"\n";
    let error =
        contract::rust(&contract::compile(source).unwrap(), &Default::default()).unwrap_err();
    assert!(
        error.contains("ContractValue") && error.contains("rename"),
        "{error}"
    );
}

#[test]
fn rust_names_escape_keywords_and_refuse_colliding_fields() {
    let source = "type type = {\n  value: number,\n}\ncomponent App:\n  state row = type(value=1)\n  view:\n    text \"x\"\n";
    let rust = contract::rust(&contract::compile(source).unwrap(), &Default::default()).unwrap();
    assert!(rust.contains("pub struct r#type {"));
    assert!(rust.contains("impl ContractValue for r#type {"));
    let source = "type Row = {\n  a-b: number,\n  a_b: number,\n}\ncomponent App:\n  state row = Row(a-b=1, a_b=2)\n  view:\n    text \"x\"\n";
    let error =
        contract::rust(&contract::compile(source).unwrap(), &Default::default()).unwrap_err();
    assert!(
        error.contains("a-b") && error.contains("a_b") && error.contains("Row"),
        "{error}"
    );
}

#[test]
fn both_rust_printers_refuse_type_names_that_collide_in_one_scope() {
    use exact_plan::{builder::PlanBuilder, TypesId};
    let source = "type A-B = {\n  x: number,\n}\ntype A_B = {\n  y: string,\n}\ncomponent App:\n  state one = A-B(x=1)\n  state two = A_B(y=\"two\")\n  view:\n    text \"x\"\n";
    let plan = contract::compile(source).unwrap();
    let check = |result: Result<String, String>| {
        let error = result.unwrap_err();
        assert!(error.contains("A-B") && error.contains("A_B"), "{error}");
    };
    check(contract::rust(&plan, &Default::default()));
    for separate in [false, true] {
        let mut b = PlanBuilder::from_plan(plan.clone());
        for (name, extension) in [
            ("A-B", "one"),
            ("A_B", if separate { "two" } else { "one" }),
        ] {
            let ty = TypesId(
                plan.types
                    .iter()
                    .position(|t| plan.str(t.name) == name)
                    .unwrap() as u32,
            );
            let source = b.source(name, &[], ty);
            b.module(
                source,
                (extension, extension),
                name,
                false,
                false,
                "never",
                "",
                "{}",
            );
        }
        let binding = contract::module_rust(&b.finish().unwrap());
        if separate {
            assert_eq!(binding.unwrap().matches("pub struct A_B {").count(), 2);
        } else {
            check(binding);
        }
    }
}

#[test]
fn both_rust_printers_use_camel_case_for_scoped_shape_names() {
    use exact_plan::{builder::PlanBuilder, TypesId};

    let source = "type Point__geometry_file_2 = {\n  x: number,\n}\ntype Rect__geometry_file_2 = {\n  points: option<Point__geometry_file_2>[],\n}\ncomponent App:\n  resource rect = load() as shape Rect__geometry_file_2\n  view:\n    text \"x\"\n";
    let plan = contract::compile(source).unwrap();
    let mut b = PlanBuilder::from_plan(plan.clone());
    let ty = TypesId(
        plan.types
            .iter()
            .position(|t| plan.str(t.name) == "Rect__geometry_file_2")
            .unwrap() as u32,
    );
    let source = b.source("bounds", &[], ty);
    b.module(
        source,
        ("geometry", "@fixture/geometry"),
        "bounds",
        false,
        false,
        "never",
        "",
        "{}",
    );
    for rust in [
        contract::rust(&plan, &Default::default()).unwrap(),
        contract::module_rust(&b.finish().unwrap()).unwrap(),
    ] {
        for expected in [
            "pub struct PointGeometryFile2 {",
            "pub struct RectGeometryFile2 {",
            "pub points: ::std::vec::Vec<::core::option::Option<PointGeometryFile2>>",
        ] {
            assert!(rust.contains(expected), "{expected}\n{rust}");
        }
    }
    let source = "type Point__geometry = {\n  x: number,\n}\ntype PointGeometry = {\n  y: number,\n}\ncomponent App:\n  view:\n    text \"x\"\n";
    let error =
        contract::rust(&contract::compile(source).unwrap(), &Default::default()).unwrap_err();
    assert!(
        error.contains("Point__geometry") && error.contains("PointGeometry"),
        "{error}"
    );
}

#[test]
fn llp1260_rust_plan_value_typed_sources_and_zero_dep_json() {
    let src = r#"type Hud = {
  score: number,
  label: string,
  note: string?,
  tags: string[],
}
component App:
  resource stats = loadStats("a", 2) as shape Hud
  view:
    text stats.label
"#;
    let plan = contract::compile(src).unwrap();

    // 1. ValueCrate::Plan + emit_sources: true
    let opts = contract::RustOptions {
        value_crate: contract::ValueCrate::Plan,
        emit_value: true,
        emit_sources: true,
        emit_json: false,
    };
    let generated = contract::rust_with_options(&plan, &Default::default(), &opts).unwrap();
    assert!(generated.contains("::exact_plan::Value"), "{generated}");
    assert!(
        !generated.contains("::exact_data_seam::Value"),
        "{generated}"
    );
    assert!(generated.contains("pub trait Sources {"), "{generated}");
    assert!(generated.contains("fn load_stats(&mut self"), "{generated}");
    assert!(
        generated.contains("pub fn dispatch_source<S: Sources>"),
        "{generated}"
    );

    // 2. rust_json compiles with ZERO external crates (--extern empty) and handles escaping, None -> null, NaN refusal.
    let json_code = contract::rust_json(&plan, &Default::default()).unwrap();
    assert!(!json_code.contains("exact_plan"), "{json_code}");
    assert!(!json_code.contains("exact_data_seam"), "{json_code}");
    assert!(!json_code.contains("serde"), "{json_code}");

    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let dir = std::env::temp_dir().join(format!("exact_llp1260_json_{nanos}"));
    std::fs::create_dir_all(&dir).unwrap();
    let rs = dir.join("hud_json.rs");
    let bin = dir.join("hud_json_bin");
    std::fs::write(
        &rs,
        format!(
            "{json_code}\n\
             fn main() {{\n\
                 let h = Hud {{ score: 42.0, label: \"a\\\"b\\\\c\\x00d\\u{{2028}}e\\u{{2029}}\".into(), note: None, tags: vec![\"x\".into()] }};\n\
                 let mut buf = String::new();\n\
                 h.write_json(&mut buf).unwrap();\n\
                 assert_eq!(buf, r#\"{{\"score\":42,\"label\":\"a\\\"b\\\\c\\u0000d\\u2028e\\u2029\",\"note\":null,\"tags\":[\"x\"]}}\"#);\n\
                 let bad = Hud {{ score: f64::NAN, ..Default::default() }};\n\
                 let mut bad_buf = String::new();\n\
                 assert!(bad.write_json(&mut bad_buf).is_err());\n\
             }}\n"
        ),
    )
    .unwrap();
    let compile = std::process::Command::new("rustc")
        .arg("--edition=2021")
        .arg(&rs)
        .arg("-o")
        .arg(&bin)
        .output()
        .expect("invoke rustc");
    assert!(
        compile.status.success(),
        "rustc failed:\n{}",
        String::from_utf8_lossy(&compile.stderr)
    );
    let run = std::process::Command::new(&bin)
        .output()
        .expect("run hud_json_bin");
    let _ = std::fs::remove_dir_all(&dir);
    assert!(
        run.status.success(),
        "hud_json_bin failed:\n{}",
        String::from_utf8_lossy(&run.stderr)
    );
}

// Read the original Rust declarations. A removed or ambiguous fixture is a
// build failure. Authored JavaScript never supplies a splice point.
use quote::{quote, ToTokens};
use std::{
    fs,
    path::{Path, PathBuf},
};
use syn::{visit::Visit, Expr, ExprCall, Item, ItemFn, Local, Pat, Stmt};

fn input(path: &str) -> syn::File {
    println!("cargo:rerun-if-changed={path}");
    syn::parse_file(&fs::read_to_string(path).unwrap()).unwrap()
}
fn function<'a>(file: &'a syn::File, name: &str) -> &'a ItemFn {
    let hits = file
        .items
        .iter()
        .filter_map(|item| match item {
            Item::Fn(f) if f.sig.ident == name => Some(f),
            _ => None,
        })
        .collect::<Vec<_>>();
    match hits.as_slice() {
        [f] => f,
        _ => panic!("expected one {name} function"),
    }
}
fn name(p: &Pat) -> Option<&syn::Ident> {
    match p {
        Pat::Ident(i) => Some(&i.ident),
        Pat::Type(t) => name(&t.pat),
        _ => None,
    }
}
#[derive(Default)]
struct Body<'a> {
    locals: Vec<&'a Local>,
    programs: Vec<&'a Expr>,
}
impl<'a> Visit<'a> for Body<'a> {
    fn visit_local(&mut self, l: &'a Local) {
        self.locals.push(l);
        syn::visit::visit_local(self, l)
    }
    fn visit_expr_call(&mut self, c: &'a ExprCall) {
        if matches!(c.func.as_ref(),Expr::Path(p) if p.path.is_ident("program")) {
            assert_eq!(c.args.len(), 1);
            self.programs.push(&c.args[0]);
        }
        syn::visit::visit_expr_call(self, c)
    }
}
fn body(f: &ItemFn) -> Body<'_> {
    let mut b = Body::default();
    b.visit_block(&f.block);
    b
}
fn binding<'a>(b: &Body<'a>, id: &str) -> &'a Local {
    let matches = b
        .locals
        .iter()
        .filter(|l| name(&l.pat).is_some_and(|n| n == id))
        .collect::<Vec<_>>();
    match matches.as_slice() {
        [l] => l,
        _ => panic!("expected one {id} binding"),
    }
}
fn program(f: &ItemFn) -> &Expr {
    match body(f).programs.as_slice() {
        [expr] => expr,
        _ => panic!("expected one program input"),
    }
}
pub fn generate(build: &cc::Build, archive: &str) {
    let out = PathBuf::from(std::env::var_os("OUT_DIR").unwrap());
    shared_cases(&out);
    let bench = input("../bench/src/main.rs");
    let seam = input("../bench/src/seam.rs");
    let cases = input("../conformance/tests/hand_written.rs");
    let dirs = binding(
        &body(function(&cases, "seeded_hand_written_core_cases")),
        "groups",
    );
    let j1 = binding(&body(function(&bench, "j1")), "src");
    let j2 = program(function(&seam, "j2"));
    let j3 = program(function(&bench, "j3"));
    let j7 = program(function(&bench, "j7"));
    let j8 = function(&bench, "launch_module");
    let data = function(&seam, "data");
    let stmts = &function(&bench, "j3").block.stmts;
    let input = binding(&body(function(&bench, "j3")), "input");
    let index = stmts
        .iter()
        .position(|s| matches!(s,Stmt::Local(l) if std::ptr::eq(l,input)))
        .unwrap();
    let prelude = &stmts[..index];
    let fixtures = quote! {
        fn dirs()->&'static [(&'static str,&'static [(Expect<'static>,&'static str)])]{#dirs groups}
        fn j1(shapes:u32)->String{#j1 src}
        const J2:&str=#j2;
        const J3:&str=#j3;
        const J7:&str=#j7;
        fn reply()->String{#(#prelude)* reply}
        #j8
        #data
    };
    fs::write(
        out.join("fixtures.rs"),
        fixtures.into_token_stream().to_string(),
    )
    .unwrap();
    assert_eq!(
        std::env::var("HOST"),
        std::env::var("TARGET"),
        "measure native linked binaries on the build host"
    );
    let compiler = out.join("bake");
    println!("cargo:rerun-if-changed=build/bake.c");
    let status = build
        .get_compiler()
        .to_command()
        .arg("build/bake.c")
        .arg(out.join(archive))
        .args(["-lm", "-o"])
        .arg(&compiler)
        .status()
        .unwrap();
    assert!(status.success(), "link the fixture compiler");
    let launch = out.join("launch.mjs");
    let mut text = String::from("const names=[");
    for i in 0..512 {
        text.push_str(&format!(
            "'platform-{i:03}-{}',",
            "local-express-".repeat(8)
        ));
    }
    text.push_str("];let total=0;for(const name of names)total+=name.length;export function main(){return total}");
    fs::write(&launch, text).unwrap();
    for (source, kind, target) in [
        ("src/door.js", "global", "door.bc"),
        ("build/minimal.mjs", "module", "minimal.bc"),
        (launch.to_str().unwrap(), "module", "launch.bc"),
    ] {
        if !Path::new(source).starts_with(&out) {
            println!("cargo:rerun-if-changed={source}");
        }
        assert!(
            std::process::Command::new(&compiler)
                .args([Path::new(source), &out.join(target), Path::new(kind)])
                .status()
                .unwrap()
                .success(),
            "bake {source}"
        );
    }
}

// Give the original assertions a generic module constructor. The register
// VM's shape registration is implicit in JsRealm::start_call's shapes.
fn shared_cases(out: &Path) {
    let sdk = input("../conformance/tests/stand_in_fixtures.rs");
    let limits = input("../conformance/tests/containment.rs");
    let rec = function(&sdk, "rec");
    let list = function(&sdk, "list");
    let sdk_cases = sdk
        .items
        .iter()
        .filter_map(|it| match it {
            Item::Fn(f) if f.attrs.iter().any(|a| a.path().is_ident("test")) => Some(f),
            _ => None,
        })
        .map(|f| {
            let stmts = &f.block.stmts;
            let name = f.sig.ident.to_string();
            quote! {{#(#stmts)* println!("CASE {} pass",#name);}}
        });
    let probe_body = &function(&limits, "probe").block.stmts;
    let limit_cases = [
        "seeded_fuel_bypasses_finally",
        "seeded_byte_cap_growth",
        "seeded_byte_cap_before_backing_allocation",
        "seeded_fuel_and_catchable_depth",
    ]
    .map(|name| {
        let b = &function(&limits, name).block.stmts;
        quote! {#(#b)* ; println!("CASE {} pass",#name);}
    });
    let code = quote! {
        #rec #list
        use super::NoHost as LocalHost;

        fn invoke<R:Candidate>(r:&mut R,name:&str)->CallOutcome{
            r.start_call(name,&[],&[],&Shape::Unit,&mut NoHost)
        }
        pub(super) fn sdk<R:Candidate>()->Check<()>{
            let module=module::<R>;
            #(#sdk_cases)*
            Ok(())
        }
        fn probe<R:Candidate>(src:&str,limits:Limits,kind:LimitKind){
            let module=module::<R>;
             #(#probe_body)*
        }
        pub(super) fn limits<R:Candidate>()->Check<()>{
            let probe=probe::<R>;
            let module=module::<R>;
            #(#limit_cases)*
            Ok(())
        }
    };
    fs::write(out.join("shared_cases.rs"), code.to_string()).unwrap();
}

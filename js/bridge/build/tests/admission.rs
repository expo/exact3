#![forbid(unsafe_code)]
use exact_js_bridge::Manifest;
use exact_js_syntax::modules::Source;
use exact_js_vm_api::*;

#[test]
fn seeded_build_lists_every_missing_provider_before_evaluation() {
    let entry = Source{name:"entry.ts".into(),text:"export function read(){return [1n,/x/u,new Uint8Array(2),new Intl.Collator(), 'x'.normalize(), structuredClone(1)]}".into()};
    let manifest = Manifest {
        units: u32::MAX,
        ..Default::default()
    };
    let errors = exact_js_authoring::bundle(&manifest, &entry, |_, _| None)
        .err()
        .expect("missing providers");
    let all = errors
        .iter()
        .map(|d| d.message.as_str())
        .collect::<Vec<_>>()
        .join("\n");
    for field in [
        "Providers.regexp",
        "Providers.typed",
        "Providers.bigint",
        "Providers.normalizer",
        "Providers.intl",
        "Providers.cloner",
    ] {
        assert!(all.contains(field), "{all}");
    }
}

#[test]
fn seeded_unregistered_external_platform_module_is_a_build_failure() {
    let manifest = Manifest {
        units: BuiltinUnit::Abort as u32 | BuiltinUnit::Request as u32,
        ..Default::default()
    };
    let entry = Source {
        name: "app.ts".into(),
        text: "export function f(){return [new Request('x'), new AbortController()]}".into(),
    };
    let errors = exact_js_authoring::bundle(&manifest, &entry, |_, _| None)
        .err()
        .unwrap();
    let text = format!("{errors:?}");
    for name in ["AbortController", "Request", "exact:abort", "exact:request"] {
        assert!(text.contains(name), "{text}");
    }
}

#[test]
fn unused_host_declarations_refuse_ambiguous_options_by_name() {
    let source = Source {
        name: "app.ts".into(),
        text: "export function read(){return 1}".into(),
    };
    let bytes = exact_js_authoring::bundle(&Manifest::default(), &source, |_, _| None).unwrap();
    for (inner, diagnosis) in [
        (Shape::Unit, "optional unit"),
        (Shape::Option(Box::new(Shape::String)), "nested option"),
    ] {
        let entries = [platform::DeclaredHostEntry {
            module: "store",
            name: "save",
            operation: 77,
            asynchronous: true,
            parameters: &[(
                "values",
                Shape::List(Box::new(Shape::Option(Box::new(inner)))),
            )],
        }];
        let manifest = Manifest {
            entries: &entries,
            ..Default::default()
        };
        let build = exact_js_authoring::bundle(&manifest, &source, |_, _| None);
        let code = exact_js_vm::Realm::verify_bytecode(&bytes).unwrap();
        let admit = code.admit_host_entries(&entries, &[]);
        for message in [
            build.err().map(|errors| errors[0].message.clone()),
            admit.err().map(|error| error.message),
        ] {
            let message = message.expect("unused declaration must be checked");
            assert!(
                message.contains("save.values") && message.contains(diagnosis),
                "{message}"
            );
        }
    }
}

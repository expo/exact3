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
fn seeded_request_and_abort_build_and_what_is_not_offered_is_refused_by_name() {
    let build = |units: u32, text: &str| {
        let manifest = Manifest {
            units,
            ..Default::default()
        };
        let entry = Source {
            name: "app.ts".into(),
            text: text.into(),
        };
        exact_js_authoring::bundle(&manifest, &entry, |_, _| None)
    };
    // A grant covers the modules its module imports.
    let program =
        "export function f(){return [new AbortController().signal.aborted, new EventTarget()]}";
    build(BuiltinUnit::Abort as u32, program).unwrap();
    // A unit the manifest does not grant is named with its module.
    let program =
        "export function f(){return [new Request('https://a.invalid/x'), new AbortController()]}";
    let errors = build(0, program).err().unwrap();
    let text = format!("{errors:?}");
    for name in ["AbortController", "Request", "exact:abort", "exact:request"] {
        assert!(text.contains(name), "{text}");
    }
    // Granted, every module of a Request is found: what is left to supply
    // is the provider of the regular expressions its fetch module uses.
    let granted = BuiltinUnit::Request as u32;
    let errors = build(granted, program).err().unwrap();
    assert!(
        errors.iter().all(|d| d.code != "s2.platform-unit")
            && format!("{errors:?}").contains("RegExp"),
        "{errors:?}"
    );
    let errors = build(granted, "export function f(){return new ReadableStream()}")
        .err()
        .unwrap();
    assert!(
        errors[0].code == "s2.platform-unit" && errors[0].message.contains("exact:streams"),
        "{errors:?}"
    );
    // What no unit offers is refused by name, with what to use in its place.
    for (name, fix) in [
        ("FormData", "URLSearchParams"),
        ("Blob", "Uint8Array"),
        ("File", "Uint8Array"),
        ("WritableStream", "getReader"),
        ("TransformStream", "getReader"),
        ("XMLHttpRequest", "fetch"),
        ("EventSource", "stream"),
    ] {
        let errors = build(
            u32::MAX,
            &format!("export function f(){{return new {name}()}}"),
        )
        .err()
        .unwrap_or_else(|| panic!("{name} built"));
        assert!(
            errors.iter().any(|d| d.code == "s2.platform-global"
                && d.message.starts_with(&format!("{name} is not offered. "))
                && d.message.contains(fix)),
            "{errors:?}"
        );
        // A probe of the name is not a use of it.
        build(0, &format!("export function f(){{return typeof {name}}}")).unwrap();
        build(
            0,
            &format!("export function f({name}: number){{return {name}}}"),
        )
        .unwrap();
    }
}

/// The names that link the unit that holds a body in every form, and the
/// streams it is read through; and the seeds beside them that must not: a
/// body named as text, any of them in a program that fetches nothing, and
/// any of them without the grant.
#[test]
fn seeded_only_a_body_read_or_sent_in_a_form_of_its_own_links_the_units_that_hold_one() {
    use exact_js_syntax::{analyze, Mode, Options};
    let granted = Options {
        platform_units: platform::AUTHOR_UNITS,
        ..Default::default()
    };
    let units = |source: &str, options: &Options| {
        analyze(source, Mode::Module, options)
            .unwrap()
            .required_units
    };
    let streams = BuiltinUnit::Streams as u32;
    let bodies = BuiltinUnit::Bodies as u32;
    for (source, links) in [
        (
            "export async function f(u) { return (await fetch(u)).text(); }",
            0,
        ),
        (
            "export async function f(u) { return (await fetch(u)).json(); }",
            0,
        ),
        (
            "export function f(u) { return fetch(u, {method: 'POST', body: 'x'}); }",
            0,
        ),
        (
            "export function f(u, x) { return fetch(u, {method: 'POST', body: JSON.stringify(x)}); }",
            0,
        ),
        (
            "export function f(u) { return new Headers({a: 'b'}).get('a'); }",
            0,
        ),
        ("export function f() { return new Response('x'); }", 0),
        ("export function f(u) { return new Request(u); }", 0),
        // A body named in a program that fetches nothing.
        ("export function f(held) { return held.body; }", 0),
        ("export function f(held, how) { return held[how](); }", 0),
        ("export function f(bytes) { return {body: bytes}; }", 0),
        (
            "export function f(u, bytes) { return fetch(u, {method: 'POST', body: bytes}); }",
            bodies,
        ),
        (
            "export async function f(u) { return (await fetch(u)).body; }",
            bodies | streams,
        ),
        (
            "export async function f(u) { return (await fetch(u)).bytes(); }",
            bodies | streams,
        ),
        (
            "export async function f(u) { return (await fetch(u)).arrayBuffer(); }",
            bodies | streams,
        ),
        (
            "export async function f(u) { return (await fetch(u)).clone(); }",
            bodies | streams,
        ),
        (
            "export async function f(u) { const {body} = await fetch(u); return body; }",
            bodies | streams,
        ),
        (
            "export async function f(u, how) { return (await fetch(u))[how](); }",
            bodies | streams,
        ),
        ("export function f() { return new ReadableStream(); }", streams),
    ] {
        let both = bodies | streams;
        assert_eq!(units(source, &granted) & both, links, "{source}");
        assert_eq!(units(source, &Options::default()) & both, 0, "{source}");
        assert_eq!(units(source, &granted) >> 31, 0, "{source}");
    }
    // A listener links events, and a timed signal the timers that arm it.
    let events = BuiltinUnit::Events as u32;
    let timers = BuiltinUnit::Timers as u32;
    let source = "export function f(target) { target.addEventListener('x', () => {}); }";
    assert_ne!(units(source, &granted) & events, 0);
    assert_eq!(units(source, &Options::default()) & events, 0);
    let source = "export function f() { return AbortSignal.timeout(5); }";
    assert_ne!(units(source, &granted) & timers, 0);
    let source = "export function f() { return AbortSignal.abort(); }";
    assert_eq!(units(source, &granted) & (timers | events), 0);
    // A socket told to take binary frames is the one that takes them.
    let sockets = BuiltinUnit::SocketEvents as u32;
    let source = "export function f(u) { new WebSocket(u).binaryType = 'arraybuffer'; }";
    assert_ne!(units(source, &granted) & sockets, 0);
    let source = "export function f(u) { new WebSocket(u).onmessage = null; }";
    assert_eq!(units(source, &granted) & sockets, 0);
    let source = "export function f(held) { held.binaryType = 'arraybuffer'; }";
    assert_eq!(units(source, &granted) & sockets, 0);
    // A socket told to take binary frames links the buffers they arrive in.
    let typed = BuiltinUnit::TypedArrays as u32;
    let source = "export function f(socket) { socket.binaryType = 'arraybuffer'; }";
    assert_ne!(units(source, &granted) & typed, 0);
    assert_eq!(units(source, &Options::default()) & typed, 0);
    let source = "export function f(socket) { socket.onmessage = null; }";
    assert_eq!(units(source, &granted) & typed, 0);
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

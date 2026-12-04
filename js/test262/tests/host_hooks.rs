use exact_js_test262::ibex::IbexEngine;
use exact_js_test262::run::{run_program, End, Files};
use exact_js_test262::Kind;

struct Empty;
impl Files for Empty {
    fn harness(&self, _: &str) -> Result<String, String> {
        unreachable!()
    }
    fn fixture(&self, _: &str, _: &str) -> Option<String> {
        None
    }
}

#[test]
fn seeded_host_detachment_invalidates_existing_views() {
    let run = run_program(
        &IbexEngine,
        &Empty,
        "test/harness/host-detach.js",
        r#""use strict";
        const buffer = new ArrayBuffer(8);
        const view = new Uint8Array(buffer);
        const data = new DataView(buffer);
        view[0] = 7;
        if ($262.global !== globalThis || globalThis.$262 !== $262) throw Error('global');
        $262.detachArrayBuffer(buffer);
        $262.detachArrayBuffer(buffer);
        if (buffer.byteLength !== 0 || view.length !== 0 || view[0] !== undefined) throw Error('view');
        let refused = false;
        try { data.getUint8(0); } catch (e) { refused = e instanceof TypeError; }
        if (!refused) throw Error('DataView');"#,
        Kind::Script { strict: true },
    );
    assert_eq!(run.end, End::Completed);
}

#[test]
fn seeded_async_harness_publishes_done_on_the_global_object() {
    use exact_js_test262::run::{judge, run_test, State};
    use exact_js_test262::suite::Dir;
    let files = Dir(std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/sample"));
    let state = run_test(
        &IbexEngine,
        &files,
        "test/harness/async-flag-global.js",
        r#"/*---
flags: [async, onlyStrict]
---*/
assert.sameValue(globalThis.$DONE, $DONE);
Promise.resolve(7).then(x => {
    assert.sameValue(x, 7);
    $DONE();
});"#,
        judge,
    );
    assert_eq!(state, State::Passed);
}

#[test]
fn seeded_the_host_object_is_installed_for_a_property_only_access() {
    // No free reference to the host object's name: the test reaches it only
    // as a property of the global object.
    let run = run_program(
        &IbexEngine,
        &Empty,
        "test/harness/host-property.js",
        r#""use strict";
        const buffer = new ArrayBuffer(8);
        globalThis.$262.detachArrayBuffer(buffer);
        if (buffer.byteLength !== 0 || typeof globalThis.$262.global !== 'object') throw Error('host');"#,
        Kind::Script { strict: true },
    );
    assert_eq!(run.end, End::Completed);
}

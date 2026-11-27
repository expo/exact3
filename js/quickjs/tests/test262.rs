#![cfg(feature = "test262")]

use exact_js_quickjs::test262::QuickJs;
use exact_js_test262::run::{judge, run_test, Files, State};

struct Suite {
    broken_harness: bool,
}
impl Files for Suite {
    fn harness(&self, name: &str) -> Result<String, String> {
        let text = match name {
            "assert.js" if self.broken_harness => "let = ;",
            "doneprintHandle.js" => "function $DONE(){print('Test262:AsyncTestComplete')}",
            _ => "",
        };
        Ok(text.into())
    }
    fn fixture(&self, _: &str, specifier: &str) -> Option<String> {
        (specifier == "./dep_FIXTURE.js").then(|| "export const n = 7;".into())
    }
}
fn run(text: &str, broken_harness: bool) -> State {
    run_test(
        &QuickJs,
        &Suite { broken_harness },
        "test/unit/main.js",
        text,
        judge,
    )
}
#[test]
fn harness_and_both_script_modes_are_required() {
    let sloppy_only = "/*---\n---*/\nif (function(){return this}() === undefined) throw 7;";
    assert!(matches!(run(sloppy_only, false), State::Failed(_)));
    assert_eq!(
        run(
            &sloppy_only.replace("---*/", "flags: [noStrict]\n---*/"),
            false
        ),
        State::Passed
    );

    let negative = "/*---\nnegative:\n  phase: parse\n  type: SyntaxError\n---*/\nlet x = ;";
    assert_eq!(run(negative, false), State::Passed);
    assert!(matches!(run(negative, true), State::Failed(_)));
}
#[test]
fn module_links_and_drains_jobs_before_its_async_verdict() {
    let good = "
/*---
flags: [module, async]
---*/
import {n} from './dep_FIXTURE.js';
if (n !== 7) throw new Error();
await Promise.resolve();
$DONE();
";
    assert_eq!(run(good, false), State::Passed);
    assert_eq!(
        run(&good.replace("$DONE();", ""), false),
        State::Failed("async: $DONE not called".into())
    );
}

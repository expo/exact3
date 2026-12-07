//! Every task's two references compile, pass every hidden check, and run
//! identically; every seeded broken program is refused for its own reason;
//! a fault seeded in the trial surface's lowering is caught by the
//! equivalence check.

use contract_syntax::{File, Node};
use std::path::{Path, PathBuf};
use surface_compare::grade::{self, Outcome, Task};
use surface_compare::{compile, compile_tsx, front_end, structure};

const TASKS: [&str; 6] = [
    "01-forms",
    "02-async-failure",
    "03-navigation",
    "04-reuse",
    "05-debugging",
    "06-native-integration",
];

fn dir(task: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tasks").join(task)
}

fn read(task: &str, f: &str) -> String {
    std::fs::read_to_string(dir(task).join(f)).unwrap_or_else(|e| panic!("{task}/{f}: {e}"))
}

fn plan_of(task: &str, f: &str) -> exact_plan::Plan {
    let text = read(task, f);
    let built = match f.ends_with(".tsx") {
        true => compile_tsx(&text),
        false => compile::compile_contract(&text),
    };
    built.unwrap_or_else(|e| {
        panic!("{task}/{f} is refused: {}", contract::format_compile_errors(&e))
    })
}

fn run(task: &str, plan: &exact_plan::Plan) -> Outcome {
    grade::run(plan, &Task::load(&dir(task)).unwrap()).unwrap()
}

#[test]
fn the_task_directories_are_the_six_named() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("tasks");
    let mut found: Vec<String> = std::fs::read_dir(root)
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into())
        .collect();
    found.sort();
    assert_eq!(found, TASKS);
    for task in TASKS {
        for f in [
            "spec.md",
            "reference.contract",
            "reference.tsx",
            "accept.test.contract",
            "seed_broken.contract",
            "seed_broken.tsx",
        ] {
            assert!(dir(task).join(f).is_file(), "{task}/{f} is missing");
        }
    }
}

/// The shared passes are the compiler's: each Contract reference's plan is
/// byte-equal to `contract::compile`'s.
#[test]
fn the_shared_passes_build_the_compilers_plan() {
    for task in TASKS {
        let text = read(task, "reference.contract");
        let ours = compile::compile_contract(&text).unwrap().encode();
        assert_eq!(ours, contract::compile(&text).unwrap().encode(), "{task}");
    }
}

#[test]
fn both_references_pass_every_hidden_check_and_run_identically() {
    for task in TASKS {
        let tests = contract::tests(&read(task, "accept.test.contract")).unwrap();
        assert!(tests.len() >= 2, "{task} has {} tests", tests.len());
        let (cp, tp) = (plan_of(task, "reference.contract"), plan_of(task, "reference.tsx"));
        assert!(cp.encode() == tp.encode(), "{task}: the two references lower to different plans");
        let (c, t) = (run(task, &cp), run(task, &tp));
        assert_eq!(c.failures, [], "{task}: the Contract reference fails");
        assert_eq!(t.failures, [], "{task}: the TSX-like reference fails");
        assert_eq!(
            c.trace.iter().filter(|l| l.starts_with("== test ")).count(),
            tests.len(),
            "{task}"
        );
        assert!(
            c.trace.iter().filter(|l| l.starts_with("view ")).count() >= 10,
            "{task}: a trace that shows little"
        );
        grade::compare(&c, &t).unwrap_or_else(|e| panic!("{task}: {e}"));
        let tasked = Task::load(&dir(task)).unwrap();
        let contract = contract_syntax::parse(&read(task, "reference.contract")).unwrap();
        let tsx = front_end(&read(task, "reference.tsx")).unwrap();
        assert_eq!(structure::check(&contract, &tasked), [], "{task}: the Contract reference");
        assert_eq!(structure::check(&tsx, &tasked), [], "{task}: the TSX-like reference");
    }
}

/// Copy-pasted steppers and an inline card do everything the task's
/// behaviour checks ask, and fail its structure: three uses of one
/// stepper and a wrapper with a slot around the summary.
#[test]
fn reuse_is_checked_by_structure_not_by_names() {
    let task = "04-reuse";
    let tasked = Task::load(&dir(task)).unwrap();
    let text = read(task, "seed_inline.tsx");
    let out = run(task, &plan_of(task, "seed_inline.tsx"));
    assert_eq!(out.failures, [], "the copy-pasted program's behaviour");
    // One entry point grades a candidate's behaviour and its structure.
    let found = grade::grade_candidate(&front_end(&text).unwrap(), &tasked).unwrap().failures;
    let reasons: Vec<&str> = found.iter().map(|f| f.reason.as_str()).collect();
    assert_eq!(found.len(), 2, "{reasons:#?}");
    assert!(reasons[0].starts_with("no one component holds the testIds ending"), "{reasons:?}");
    assert!(reasons[1].starts_with("no component with a slot is used around `summary`"));
    assert!(found.iter().all(|f| f.test == structure::TEST));
    let reference = front_end(&read(task, "reference.tsx")).unwrap();
    assert_eq!(grade::grade_candidate(&reference, &tasked).unwrap().failures, []);
    // A refused candidate fails by each refusal, beside its structure.
    let wrong = read(task, "seed_inline.tsx").replacen("setRooms(rooms + 1)", "setRooms(\"x\")", 1);
    let found = grade::grade_candidate(&front_end(&wrong).unwrap(), &tasked).unwrap().failures;
    let tests: Vec<&str> = found.iter().map(|f| f.test.as_str()).collect();
    assert_eq!(tests, [grade::COMPILES, structure::TEST, structure::TEST], "{found:#?}");
    // Every stepper's buttons show their own texts: a copy whose second
    // stepper says `Add` fails by that control's name.
    let add = text.replacen("testId=\"children-more\">+<", "testId=\"children-more\">Add<", 1);
    assert_ne!(add, text);
    let found = grade::grade_candidate(&front_end(&add).unwrap(), &tasked).unwrap().failures;
    assert!(
        found.iter().any(|f| f.reason == "`children-more` shows \"Add\", not \"+\""),
        "{found:#?}"
    );
    // Names are the author's: the reference with its components renamed
    // still meets the structure.
    let renamed =
        read(task, "reference.tsx").replace("Stepper", "Counter").replace("Card", "Panel");
    assert_eq!(structure::check(&front_end(&renamed).unwrap(), &tasked), []);
    // Ids written as concatenations, `id + "-more"`, are read as the
    // templates are: the stepper is still one component used three times.
    let mut concat = read(task, "reference.tsx");
    for suffix in ["less", "value", "more", "help", "hint"] {
        let from = format!("testId={{`${{id}}-{suffix}`}}");
        assert_eq!(concat.matches(&from).count(), 1, "{from}");
        concat = concat.replace(&from, &format!("testId={{id + \"-{suffix}\"}}"));
    }
    let file = front_end(&concat).unwrap();
    assert_eq!(grade::grade_candidate(&file, &tasked).unwrap().failures, []);
    // Two uses of the stepper are not three.
    let two = read(task, "reference.contract");
    let one_less = two.replacen("      Stepper(label=\"Rooms\"", "      Other(label=\"Rooms\"", 1);
    assert_ne!(one_less, two);
    let file = contract_syntax::parse(&one_less).unwrap();
    assert_eq!(structure::check(&file, &tasked).len(), 1);
}

/// Edit `task`'s TSX-like reference by replacing `from`, which must stand
/// in it exactly once.
fn edited(task: &str, from: &str, to: &str) -> exact_plan::Plan {
    edits(task, &[(from, to)])
}

/// [`edited`], each pair in turn.
fn edits(task: &str, pairs: &[(&str, &str)]) -> exact_plan::Plan {
    let mut text = read(task, "reference.tsx");
    for (from, to) in pairs {
        assert_eq!(text.matches(from).count(), 1, "{task}: `{from}`");
        text = text.replace(from, to);
    }
    compile_tsx(&text).unwrap_or_else(|e| panic!("{task}: {e:?}"))
}

/// A program that reads the notes again in its successful save's handler
/// only, not after the failed save, passes: the read after a failure is
/// the program's choice, the read after a success is not.
#[test]
fn a_read_only_after_the_successful_save_passes() {
    let task = "02-async-failure";
    let plan = edits(
        task,
        &[
            ("refreshes: [notes], ", ""),
            ("    draft = \"\";\n", "    draft = \"\";\n    refresh(notes);\n"),
        ],
    );
    let out = run(task, &plan);
    assert_eq!(out.failures, []);
    let calls: Vec<&str> = (out.trace.iter())
        .skip_while(|l| *l != "== test a failed save keeps the draft and can be retried")
        .skip(1)
        .take_while(|l| !l.starts_with("== test "))
        .filter_map(|l| l.strip_prefix("call "))
        .collect();
    assert_eq!(
        calls,
        [
            "loadNotes()",
            "addNote(\"Call the office\") failed as unavailable",
            "addNote(\"Call the office\")",
            "loadNotes()"
        ]
    );
}

/// A program that does not read the notes again after a save misses the
/// change the server made beside it, and the grader says so.
#[test]
fn a_save_without_the_read_after_it_fails() {
    let task = "02-async-failure";
    let out = run(task, &edited(task, "refreshes: [notes], ", ""));
    let test = "a failed save keeps the draft and can be retried";
    let reasons: Vec<&str> =
        out.failures.iter().filter(|f| f.test == test).map(|f| f.reason.as_str()).collect();
    assert!(
        reasons.contains(&"`note-3` is not shown; expected \"Water the plants\""),
        "{reasons:#?}"
    );
    assert!(reasons.iter().any(|r| r.starts_with("the calls made were")), "{reasons:#?}");
}

/// A notice timed from the first press only goes at 2,000 ms after it,
/// though a second press came at 1,500 ms; the grader says so.
#[test]
fn a_timer_not_rearmed_by_a_second_press_fails() {
    let task = "06-native-integration";
    let out = run(task, &edited(task, "{ when: copied, key: presses }", "{ when: copied }"));
    let found: Vec<(&str, &str)> =
        out.failures.iter().map(|f| (f.test.as_str(), f.reason.as_str())).collect();
    assert_eq!(
        found,
        [(
            "a second copy keeps the notice two seconds from itself",
            "`copied` is not shown; expected \"Copied\""
        )]
    );
}

/// Each seed is refused for the reason its `seed.json` names, in both
/// surfaces, while its reference passes (the test above).
#[test]
fn every_seeded_broken_program_is_refused_for_its_reason() {
    let mut refused = 0;
    for task in TASKS {
        let want: serde_json::Value = serde_json::from_str(&read(task, "seed.json")).unwrap();
        for f in ["seed_broken.contract", "seed_broken.tsx"] {
            let text = read(task, f);
            let built = if f.ends_with(".tsx") {
                compile_tsx(&text)
            } else {
                compile::compile_contract(&text)
            };
            if let Some(id) = want["refused"].as_str() {
                let errors = built.err().unwrap_or_else(|| panic!("{task}/{f} compiles"));
                assert!(errors.iter().any(|e| e.id == id), "{task}/{f}: {errors:?}");
                refused += 1;
                continue;
            }
            let plan = built.unwrap_or_else(|e| panic!("{task}/{f}: {e:?}"));
            let out = run(task, &plan);
            let (test, reason) = (want["test"].as_str().unwrap(), want["reason"].as_str().unwrap());
            assert!(
                out.failures.iter().any(|x| x.test == test && x.reason.contains(reason)),
                "{task}/{f} is not refused by {test:?} for {reason:?}: {:#?}",
                out.failures
            );
            refused += 1;
        }
    }
    assert_eq!(refused, 12);
}

/// Apply `hit` to the view's nodes in preorder until it reports a change.
fn first(ns: &mut [Node], hit: &mut impl FnMut(&mut Node) -> bool) -> bool {
    ns.iter_mut().any(|n| {
        hit(n)
            || match n {
                Node::Element { children, .. } | Node::Use { children, .. } => first(children, hit),
                Node::When { then, otherwise, .. } => first(then, hit) || first(otherwise, hit),
                Node::Each { body, .. } => first(body, hit),
                Node::Match { some, none, .. } => first(&mut some.1, hit) || first(none, hit),
                Node::Children { .. } => false,
            }
    })
}

fn in_views(f: &mut File, mut hit: impl FnMut(&mut Node) -> bool) -> bool {
    f.components.iter_mut().any(|c| first(&mut c.view, &mut hit))
}

/// A seeded fault in the lowering's output: the first conditional's arms
/// swapped.
fn swap_arms(f: &mut File) -> bool {
    in_views(f, |n| match n {
        Node::When { then, otherwise, .. } => {
            std::mem::swap(then, otherwise);
            true
        }
        _ => false,
    })
}

/// A seeded fault in the lowering's output: the first event handler dropped.
fn drop_handler(f: &mut File) -> bool {
    in_views(f, |n| match n {
        Node::Element { attrs, .. } => {
            let i = attrs.iter().position(|a| matches!(a.name.as_str(), "press" | "input"));
            i.map(|i| attrs.remove(i)).is_some()
        }
        _ => false,
    })
}

/// The equivalence check refuses each seeded lowering fault, naming the
/// test and the trace line where the surfaces part.
#[test]
fn a_seeded_lowering_fault_fails_the_equivalence_check() {
    for (name, fault) in
        [("swapped arms", swap_arms as fn(&mut File) -> bool), ("dropped handler", drop_handler)]
    {
        let mut caught = Vec::new();
        for task in TASKS {
            let mut file = front_end(&read(task, "reference.tsx")).unwrap();
            if !fault(&mut file) {
                continue;
            }
            let c = run(task, &plan_of(task, "reference.contract"));
            let mutated = match compile::compile(file) {
                Ok(plan) => run(task, &plan),
                Err(e) => panic!(
                    "{task}: the {name} fault is refused by the compiler, not the check: {e:?}"
                ),
            };
            let named = grade::compare(&c, &mutated)
                .expect_err(&format!("{task}: the {name} fault runs identically"));
            assert!(named.contains("in the test"), "{named}");
            caught.push(task);
        }
        assert!(caught.len() >= 5, "the {name} fault applied to {caught:?} only");
    }
}

/// The Copy button labelled `Wrong` for assistive technology, or not
/// labelled at all, fails each test that requires its label, by name.
#[test]
fn a_wrong_accessible_label_fails_by_name() {
    let task = "06-native-integration";
    let from = "aria-label=\"Copy invite link\"";
    for (to, why) in [
        (
            "aria-label=\"Wrong\"",
            "`copy`'s accessible label is \"Wrong\", not \"Copy invite link\"",
        ),
        ("", "`copy` has no accessible label; expected \"Copy invite link\""),
    ] {
        let out = run(task, &edited(task, from, to));
        let found: Vec<(&str, &str)> =
            out.failures.iter().map(|f| (f.test.as_str(), f.reason.as_str())).collect();
        assert_eq!(
            found,
            [
                ("copy asks the platform and says so", why),
                ("a second copy keeps the notice two seconds from itself", why)
            ]
        );
    }
}

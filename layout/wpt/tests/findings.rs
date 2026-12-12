//! Seeds for inputs the converter once read differently from the browser,
//! or that could exhaust the test process. Each fails on the converter
//! before its repair.

use crate::{
    seeds::{admit, fixture, refuse, CHECK},
    values::Units,
    Outcome,
};

const AHEM: &str = r#"<link rel="stylesheet" href="/fonts/ahem.css">"#;
const READY: &str = "<script>document.fonts.ready.then(()=>checkLayout('#t'))</script>";

#[test]
fn grid_auto_margins_follow_direct_and_inherited_font_size() {
    let page = format!(
        r#"{AHEM}<div id="grid" style="display:grid;position:relative;width:120px;height:80px;font:10px/1 Ahem">
        <div id="item" style="margin:auto" data-offset-x="50" data-offset-y="35">XX</div></div>"#
    );
    for target in ["item", "grid"] {
        let script = format!(
            r#"<script>setup({{explicit_done:true}});
            document.fonts.ready.then(() => {{
                checkLayout('#grid', false);
                {target}.style.fontSize = "20px";
                item.setAttribute("data-offset-x", "40");
                item.setAttribute("data-offset-y", "30");
                checkLayout('#grid', true);
            }});</script>"#
        );
        let run = fixture(&page, &script, crate::seeds::HARNESS);
        assert!(
            matches!(run.outcome, Outcome::Matched),
            "{target}: {:?}",
            run.outcome
        );
        assert_eq!((run.reading.calls, run.reading.expectations), (2, 4));
        admit(&page.replace("10px/1", "10px"), &script);
        let stale = fixture(&page, &script.replace("40", "50"), crate::seeds::HARNESS);
        assert!(matches!(stale.outcome, Outcome::Differs(d)
            if d.attribute == "data-offset-x" && d.got == "40"));
    }
}

#[test]
fn font_resize_requires_live_sizes_on_element_boxes() {
    let script = r#"<script>document.fonts.ready.then(() => {
        grid.style.fontSize = "20px";
        checkLayout('#grid');
    });</script>"#;
    let empty = r#"<div id="grid" data-expected-height="0"></div>"#;
    refuse(empty, script, "script dynamic font");
    for contents in [
        "XX",
        r#"<canvas width="10" height="10"></canvas>"#,
        r#"<div style="font-size:150%">XX</div>"#,
        r#"<div style="width:calc(1em + 10%)">XX</div>"#,
    ] {
        let page = format!(
            r#"{AHEM}<div id="grid" style="display:grid;width:120px;font:10px/1 Ahem"
                data-expected-width="120">{contents}</div>"#
        );
        refuse(&page, script, "script dynamic font");
    }
    let fixed = format!(
        r#"{AHEM}<div id="grid" style="font:10px/1 Ahem" data-expected-height="10">X</div>"#
    );
    refuse(
        &fixed,
        &script.replace("fontSize", "lineHeight"),
        "script dynamic font",
    );
}

#[test]
fn seeded_repeated_checker_calls_are_bounded_before_they_are_stored() {
    let targets = r#"<div class="t" data-expected-height="0"></div>"#.repeat(1000);
    let calls = |n: usize| {
        format!(
            "<script>{}checkLayout('.t')</script>",
            "checkLayout('.t', false);".repeat(n - 1)
        )
    };
    // Each call visits 1,000 targets and their parent: 2,000 visits a call.
    admit(&targets, &calls(32));
    refuse(&targets, &calls(33), "checker visits");
}

#[test]
fn seeded_calc_cancels_before_it_narrows() {
    admit(
        r#"<div id="t" style="width:calc(1000000px + 50.03125px - 1000000px)" data-expected-bounding-client-rect-width="51"></div>"#,
        CHECK,
    );
    // Every additive calculation over these terms is exact in f64.
    let units = Units {
        em: 16.,
        rem: 16.,
        ahem: false,
    };
    let terms = [
        ("1000000px", 1_000_000.),
        ("999999.5px", 999_999.5),
        ("50.03125px", 50.031_25),
        ("0.03125px", 0.031_25),
        ("62500em", 1_000_000.),
        ("3.5em", 56.),
    ];
    let mut accepted = 0;
    for (a, x) in terms {
        for (b, y) in terms {
            for (c, z) in terms {
                for (op1, s1) in [("+", 1.), ("-", -1.)] {
                    for (op2, s2) in [("+", 1.), ("-", -1.)] {
                        let exact: f64 = x + s1 * y + s2 * z;
                        let value = format!("calc({a} {op1} {b} {op2} {c})");
                        let Ok(px) = units.translate_length(&value, true) else {
                            assert!(exact.abs() > 1_000_000., "{value} refused");
                            continue;
                        };
                        accepted += 1;
                        assert_eq!(px, format!("{}px", exact as f32), "{value}");
                    }
                }
            }
        }
    }
    assert!(accepted >= 500, "{accepted} calculations accepted");
}

#[test]
fn seeded_every_selected_target_supplies_an_expectation() {
    let page =
        r#"<div><div class="case" data-expected-height="0"></div><div class="case"></div></div>"#;
    refuse(
        page,
        "<script>checkLayout('.case')</script>",
        "unchecked target",
    );
    admit(
        &page.replace(
            r#"class="case">"#,
            r#"class="case" data-expected-width="784">"#,
        ),
        "<script>checkLayout('.case')</script>",
    );
}

#[test]
fn seeded_titled_style_elements_are_refused() {
    refuse(
        r#"<style title="first">#t{width:20px}</style><style title="second">#t{width:40px}</style><div id="t" data-expected-width="20"></div>"#,
        CHECK,
        "stylesheet title",
    );
}

#[test]
fn seeded_atomic_inline_spacing_only_allows_local_geometry() {
    let page = r#"<div></div><canvas width="30" height="20"></canvas>
        <div id="t" style="display:inline-grid;position:relative;grid-template:20px / 10px 40px"
             data-expected-width="50">
          <div style="grid-column:2" data-offset-x="10" data-expected-height="20"></div>
        </div>"#;
    let run = fixture(page, CHECK, crate::seeds::HARNESS);
    assert!(matches!(run.outcome, Outcome::Matched), "{:?}", run.outcome);
    assert_eq!((run.reading.elements, run.reading.expectations), (2, 3));
    assert!(run.html.unwrap().contains("</canvas>\n        <div"));
    admit(
        &page.replace(
            r#"<canvas width="30" height="20"></canvas>"#,
            r#"<div style="display:inline-flex;width:30px;height:20px"></div>"#,
        ),
        CHECK,
    );
    let changed = page.replace(r#"data-offset-x="10""#, r#"data-offset-x="11""#);
    assert!(matches!(
        fixture(&changed, CHECK, crate::seeds::HARNESS).outcome,
        Outcome::Differs(diff) if diff.attribute == "data-offset-x" && diff.got == "10"
    ));
    for unsafe_page in [
        page.replace("position:relative", "position:static"),
        page.replace("data-expected-width", "data-offset-y"),
        page.replace("data-expected-width", "data-expected-client-width"),
        format!(r#"<body data-expected-height="20">{page}"#),
        page.replace("</canvas>", "</canvas>X"),
        page.replace("<div></div>", r#"<div style="float:left"></div>"#),
        page.replace("<div></div>", r#"<div style="position:absolute"></div>"#),
        format!("<style>#t::before {{ content:''; display:block }}</style>{page}"),
    ] {
        refuse(&unsafe_page, CHECK, "font");
    }
    refuse(
        page,
        r#"<script>document.getElementById('t').setAttribute('data-offset-x','0'); checkLayout('#t');</script>"#,
        "font",
    );
}

#[test]
fn seeded_an_empty_inline_needs_a_verified_face() {
    let page = |family: &str| {
        format!(
            r#"{AHEM}<pre id="t" style="font:10px/1 Ahem" data-expected-width="784">X<span style="font:100px {family}"></span></pre>"#
        )
    };
    admit(&page("Ahem"), READY);
    refuse(&page("serif"), READY, "font");
    refuse(&page("Ahem").replace("100px", "bold 100px"), READY, "font");
}

#[test]
fn seeded_arrow_parameters_end_on_their_line() {
    let page =
        r#"<meta charset="utf-8"><div id="t" style="height:20px" data-expected-height="20"></div>"#;
    let forms = [
        "window.onload = () => {checkLayout('#t');};",
        r#"window.addEventListener("load", () => {checkLayout('#t');});"#,
        "document.fonts.ready.then(() => checkLayout('#t'))",
    ];
    let (mut refused, mut admitted) = (0, 0);
    for form in forms {
        for line in ['\n', '\r', '\u{2028}', '\u{2029}'] {
            let variant = |from: &str, to: String| {
                assert_eq!(form.matches(from).count(), 1, "{form}");
                format!("<script>{}</script>", form.replace(from, &to))
            };
            refuse(page, &variant("() =>", format!("(){line}=>")), "script");
            refused += 1;
            admit(page, &variant("=> ", format!("=>{line}")));
            admitted += 1;
        }
    }
    assert_eq!((refused, admitted), (12, 12));
}

#[test]
fn seeded_aspect_ratio_requires_a_ratio_after_auto() {
    let tokens = ["auto", "1", "2/1", "2 / 1", "0", "1/0", "-1", "x"];
    let mut values: Vec<String> = tokens.iter().map(|t| (*t).to_owned()).collect();
    for a in tokens {
        for b in tokens {
            values.push(format!("{a} {b}"));
        }
    }
    let mut accepted = 0;
    for value in &values {
        let run = fixture(
            &format!(
                r#"<div id="t" style="width:20px;aspect-ratio:{value}" data-expected-width="20"></div>"#
            ),
            CHECK,
            crate::seeds::HARNESS,
        );
        match &run.outcome {
            Outcome::Matched => accepted += 1,
            Outcome::Unsupported(reason) => assert_eq!(reason, "value aspect-ratio", "{value}"),
            other => panic!("{value}: {other:?}"),
        }
    }
    refuse(
        r#"<div id="t" style="aspect-ratio:auto auto" data-expected-width="784"></div>"#,
        CHECK,
        "value aspect-ratio",
    );
    assert!(accepted >= 7, "{accepted} of {} accepted", values.len());
}

#[test]
fn seeded_automatic_repeat_takes_only_fixed_tracks() {
    let page = |tracks: &str| {
        format!(
            r#"<div style="display:grid;width:100px;grid-template-columns:{tracks}"><div id="t" data-expected-width="20"></div></div>"#
        )
    };
    for invalid in [
        "repeat(auto-fill, minmax(1fr, 20px))",
        "repeat(auto-fit, minmax(auto, 1fr))",
        "repeat(auto-fill, 20px) 1fr",
    ] {
        refuse(&page(invalid), CHECK, "value grid-template-columns");
    }
    for valid in [
        "repeat(auto-fill, 20px)",
        "repeat(auto-fill, minmax(20px, 1fr))",
        "repeat(auto-fill, minmax(auto, 20px))",
    ] {
        let run = fixture(&page(valid), CHECK, crate::seeds::HARNESS);
        assert!(run.outcome.state() <= 1, "{valid}: {:?}", run.outcome);
    }
}

#[test]
fn seeded_viewport_overflow_counts_reachable_edges_and_resolved_margins() {
    for page in [
        r#"<style>body{margin:0}</style><div id="t" style="height:10px;margin-bottom:200%" data-expected-height="10"></div>"#,
        r#"<style>body{margin:0}</style><div id="t" style="height:10px;margin-bottom:calc(100% + 1px)" data-expected-height="10"></div>"#,
        r#"<style>html{direction:rtl;overflow:auto}</style><div id="t" style="position:absolute;left:-20px;width:10px;height:10px" data-expected-width="10"></div>"#,
    ] {
        refuse(page, CHECK, "scrollbar geometry");
    }
    // Leftward overflow in a left-to-right document cannot be scrolled to.
    admit(
        r#"<style>html{overflow:auto}</style><div id="t" style="position:absolute;left:-20px;width:10px;height:10px" data-expected-width="10"></div>"#,
        CHECK,
    );
}

#[test]
fn seeded_checker_calls_admit_only_the_literal_grammar() {
    let page = r#"<div id="t" style="height:20px" data-expected-height="20"></div>"#;
    let (mut admitted, mut refused) = (0, 0);
    for prefix in ["", "window.", "self.", "window ."] {
        for quote in ['\'', '"', '`'] {
            for selector in ["#t", "#t, #t", "", "#t\\n"] {
                for argument in ["", ", true", ", false", ", 1", ","] {
                    for end in ["", ";", ";;", ")"] {
                        let call =
                            format!("{prefix}checkLayout({quote}{selector}{quote}{argument}){end}");
                        let run = fixture(
                            &format!(r#"<meta charset="utf-8">{page}"#),
                            &format!("<script>{call}</script>"),
                            crate::seeds::HARNESS,
                        );
                        // The browser runs one literal call that completes the harness.
                        let literal = matches!(prefix, "" | "window.")
                            && quote != '`'
                            && matches!(selector, "#t" | "#t, #t")
                            && matches!(argument, "" | ", true")
                            && matches!(end, "" | ";");
                        match run.outcome {
                            Outcome::Matched => {
                                assert!(literal, "{call} admitted");
                                admitted += 1;
                            }
                            Outcome::Unsupported(_) => {
                                assert!(!literal, "{call}: {:?}", run.outcome);
                                refused += 1;
                            }
                            other => panic!("{call}: {other:?}"),
                        }
                    }
                }
            }
        }
    }
    assert_eq!((admitted, refused), (32, 928));
}

#[test]
fn seeded_invalid_align_self_preserves_the_cascade() {
    admit(
        r#"<style>#t { align-self:center }</style>
        <div style="display:flex;position:relative;height:50px">
          <div id="t" style="align-self:LEFT !important;height:10px" data-offset-y="20"></div>
        </div>"#,
        CHECK,
    );
    admit(
        r#"<style>#t { align-self:end; align-self:right; -webkit-align-self:left; justify-self:right }</style>
        <div style="display:grid;position:relative;grid-template:50px / 60px">
          <div id="t" style="width:20px;height:10px" data-offset-x="40" data-offset-y="40"></div>
        </div>"#,
        CHECK,
    );
    let page = |declaration: &str| {
        format!(
            r#"<div style="display:flex;position:relative;align-items:end;height:50px">
              <div id="t" style="{declaration};height:10px" data-expected-height="10" data-offset-y="40"></div>
            </div>"#
        )
    };
    admit(&page("align-self:left"), CHECK);
    refuse(
        &page("align-self:auto"),
        r#"<script>document.getElementById('t').style.alignSelf = 'center';
        document.getElementById('t').style.alignSelf = 'right'; checkLayout('#t');</script>"#,
        "value align-self",
    );
    for declaration in [
        "align-self:inherit",
        "align-self:safe left",
        "place-self:right center",
    ] {
        refuse(&page(declaration), CHECK, "value align-self");
    }
}

#[test]
fn seeded_honest_declarative_admissions_and_fail_closed_refusals() {
    // Non-flex intrinsic keywords lower natively onto `LengthValue::Keyword(SizeKeyword::...)`
    // and are solved by the production block/grid/positioned solvers with zero converter hacks.
    for page in [
        r#"<div id="t" style="width:min-content" data-expected-width="20"><div style="width:20px"></div></div>"#,
        r#"<div id="t" style="float:left;width:max-content" data-expected-width="20"><div style="width:20px"></div></div>"#,
        r#"<div style="display:grid"><div id="t" style="width:fit-content" data-expected-width="20"><div style="width:20px"></div></div></div>"#,
        r#"<div style="display:flex"><div id="t" style="position:absolute;width:min-content" data-expected-width="20"><div style="width:20px"></div></div></div>"#,
    ] {
        admit(page, CHECK);
    }

    // Flex-item intrinsic sizing keywords lower natively onto BoxStyle::flex_item_keywords.
    admit(
        r#"<div style="display:flex;width:100px"><div id="t" style="width:min-content" data-expected-width="30"><div style="float:left;width:30px;height:10px"></div><div style="float:left;width:20px;height:10px"></div></div></div>"#,
        CHECK,
    );
    admit(
        r#"<div style="display:flex;width:100px"><div id="t" style="flex-shrink:0;flex-basis:max-content" data-expected-width="50"><div style="float:left;width:30px;height:10px"></div><div style="float:left;width:20px;height:10px"></div></div></div>"#,
        CHECK,
    );

    // `<br style="clear: ...">` and `br { clear: ... }` are natively handled by block clearance.
    admit(
        r#"<div id="t" data-expected-height="0"><br style="clear:both"></div>"#,
        CHECK,
    );
    admit(
        r#"<style>br{clear:both}</style><div id="t" data-expected-height="0"><br></div>"#,
        CHECK,
    );
    // Unmodeled `<br>` properties still fail closed.
    refuse(
        r#"<style>br{width:10px}</style><div id="t" data-expected-height="0"><br></div>"#,
        CHECK,
        "br style",
    );

    // Unknown named grid lines on in-flow items resolve to implicit grid lines (CSS Grid 2 §8.3.1),
    // while positioned items with unknown named lines remain fail-closed (`auto` / out-of-range).
    admit(
        r#"<div style="display:grid;grid-template-columns:[a] 50px [b];grid-auto-columns:25px"><div id="t" style="grid-column:missing / auto" data-expected-width="25"></div></div>"#,
        CHECK,
    );
    // Known named lines and grid-template-areas with auto-tracks rotation are admitted.
    admit(
        r#"<div style="display:grid;grid-template-columns:[a] 40px [b] 60px [c];grid-template-rows:20px"><div id="t" style="grid-column:b / c" data-expected-width="60" data-offset-x="48"></div></div>"#,
        CHECK,
    );
    admit(
        r#"<div style="display:grid;grid-template-areas:'a b c' 'd e f';grid-template-columns:20px;grid-auto-columns:30px 40px;grid-template-rows:10px;grid-auto-rows:15px"><div id="t" style="grid-area:c" data-expected-width="40" data-expected-height="10"></div></div>"#,
        CHECK,
    );

    // Bounded single-pass style mutations execute through real `LayoutJob::txn_set_style`;
    // unverified external scripts and arbitrary JS loops remain strictly refused.
    admit(
        r#"<div id="t" style="width:100px;height:10px" data-expected-width="40"></div>"#,
        r#"<script>document.body.offsetTop; document.getElementById('t').style.width = '40px'; checkLayout('#t');</script>"#,
    );
    refuse(
        r#"<script src="support/unknown-helper.js"></script><div id="t" data-expected-height="0"></div>"#,
        "<script>checkLayout('#t');</script>",
        "external script",
    );

    // Flex justify-content: left|right, first baseline, last baseline, and align-items/self
    // self-start/self-end are admitted.
    admit(
        r#"<div style="display:flex;width:100px;justify-content:right;position:relative"><div id="t" style="width:20px;height:10px" data-offset-x="80"></div></div>"#,
        CHECK,
    );
    admit(
        r#"<div style="display:flex;direction:rtl;width:100px;justify-content:left;position:relative"><div id="t" style="width:20px;height:10px" data-offset-x="0"></div></div>"#,
        CHECK,
    );
    admit(
        r#"<div style="display:flex;flex-direction:column;height:100px;justify-content:right;position:relative"><div id="t" style="width:20px;height:10px" data-offset-y="0"></div></div>"#,
        CHECK,
    );
    admit(
        r#"<div style="display:flex;height:50px;align-items:self-end;position:relative"><div id="t" style="width:20px;height:10px" data-offset-y="40"></div></div>"#,
        CHECK,
    );
    admit(
        r#"<div style="display:flex;align-items:first baseline;position:relative"><div style="width:20px;height:30px"></div><div id="t" style="width:20px;height:10px" data-offset-y="20"></div></div>"#,
        CHECK,
    );
    admit(
        r#"<div style="display:flex;align-items:last baseline;position:relative"><div style="width:20px;height:30px"></div><div id="t" style="width:20px;height:10px" data-offset-y="20"></div></div>"#,
        CHECK,
    );

    // Viewport units (800x600), CSS color functions, z-index, scrollbar-gutter: stable with
    // scrollbar-width: none, and inner overflow: auto validated post-layout via ScrollGeometry.
    admit(
        r#"<div id="t" style="width:10vw;height:10vh;min-width:5vmin;max-width:20vmax;background:rgba(10, 20, 30, 0.5);border:2px solid hsla(120, 50%, 50%, 0.5);z-index:2" data-expected-width="84" data-expected-height="64"></div>"#,
        CHECK,
    );
    admit(
        r#"<div id="t" style="width:100px;height:40px;overflow:auto;scrollbar-gutter:stable;scrollbar-width:none" data-expected-width="100"><div style="width:80px;height:20px"></div></div>"#,
        CHECK,
    );
    refuse(
        r#"<div id="t" style="width:100px;height:40px;overflow:auto;scrollbar-gutter:stable" data-expected-width="100"><div style="width:80px;height:20px"></div></div>"#,
        CHECK,
        "scrollbar geometry",
    );
    refuse(
        r#"<div id="t" style="width:100px;height:40px;overflow:auto" data-expected-width="100"><div style="width:200px;height:20px"></div></div>"#,
        CHECK,
        "scrollbar geometry",
    );
    admit(
        r#"<div id="t" style="width:100px;height:40px;overflow:auto" data-expected-width="100"><div style="width:80px;height:20px"></div></div>"#,
        CHECK,
    );

    // Safe atomic-inline strut dominance: line-height: 0 and verified Ahem inline-grid admit;
    // non-Ahem Display::Inline (<span>) and unverified text inside an inline-grid stay refused.
    admit(
        r#"<div style="line-height:0"><div id="t" style="display:inline-block;width:30px;height:20px" data-expected-width="30" data-expected-height="20"></div></div>"#,
        CHECK,
    );
    admit(
        &format!(
            r#"{AHEM}<div id="t" style="display:inline-grid;font:20px/1 Ahem" data-expected-width="20" data-expected-height="20"><div>X</div></div>"#
        ),
        READY,
    );
    admit(
        &format!(
            r#"{AHEM}<div id="t" style="display:inline-grid;font:10px/1 Ahem" data-expected-width="10" data-expected-height="10"><div>X</div></div>"#
        ),
        READY,
    );
    refuse(
        r#"<div id="t" style="display:inline-grid;font:10px/1 serif" data-expected-width="10" data-expected-height="10"><div>X</div></div>"#,
        CHECK,
        "font",
    );

    // Replaced elements (<canvas>, inline <svg>) route through `LeafSizing::Replaced`
    // and honor natural dimensions, aspect-ratio transfer, and fail-closed on missing img src.
    admit(
        r#"<div style="display:flex"><canvas id="t" width="40" height="20" style="height:40px" data-expected-width="80" data-expected-height="40"></canvas></div>"#,
        CHECK,
    );
    admit(
        r#"<div style="display:flex"><svg id="t" viewBox="0 0 20 10" style="width:60px" data-expected-width="60" data-expected-height="30"></svg></div>"#,
        CHECK,
    );
    refuse(
        r#"<img id="t" src="missing-asset.png" data-expected-width="10">"#,
        CHECK,
        "img src",
    );

    // Bucket D solver polish: `display: flow-root`, `fit-content(...)` grid tracks,
    // multi-occurrence named grid lines, and abspos self-alignment between insets.
    admit(
        r#"<div id="t" style="display:flow-root;width:100px" data-expected-height="30"><div style="float:left;width:20px;height:30px"></div></div>"#,
        CHECK,
    );
    admit(
        r#"<div style="display:grid;width:200px;grid-template-columns:fit-content(60px) 1fr"><div id="t" data-expected-width="60"><div style="float:left;width:40px;height:10px"></div><div style="float:left;width:40px;height:10px"></div></div></div>"#,
        CHECK,
    );
    admit(
        r#"<div style="display:grid;grid-template-columns:[a] 20px [a] 30px [a] 40px"><div id="t" style="grid-column:a 2 / a 3" data-expected-width="30"></div></div>"#,
        CHECK,
    );
    admit(
        r#"<div style="position:relative;width:100px;height:80px"><div id="t" style="position:absolute;inset:0;width:20px;height:30px;justify-self:end;align-self:center" data-offset-x="80" data-offset-y="25"></div></div>"#,
        CHECK,
    );

    // Phase 3: vertical writing modes (`vertical-rl` / `vertical-lr`), orthogonal items,
    // fixed-box `::before` pseudo-elements, and CSS Sizing 4 `stretch`.
    admit(
        r#"<div style="writing-mode:vertical-rl;width:100px;height:60px;position:relative"><div id="t" style="width:20px;height:30px" data-offset-x="80" data-offset-y="0"></div></div>"#,
        CHECK,
    );
    admit(
        r#"<div style="display:grid;writing-mode:vertical-lr;grid-template-columns:40px 50px;grid-template-rows:30px;position:relative"><div id="t" style="grid-column:2;grid-row:1" data-offset-x="0" data-offset-y="40" data-expected-width="30" data-expected-height="50"></div></div>"#,
        CHECK,
    );
    admit(
        r#"<style>.item::before{content:'';display:block;width:20px;height:20px}</style><div style="position:relative;writing-mode:vertical-rl;width:40px;height:40px"><div id="t" class="item" style="position:absolute;inset:0;align-self:end" data-expected-width="20" data-offset-x="0"></div></div>"#,
        CHECK,
    );
    admit(
        r#"<div style="height:100px"><div id="t" style="height:stretch" data-expected-height="100"><div style="height:20px"></div></div></div>"#,
        CHECK,
    );
    refuse(
        r#"<div id="t" style="writing-mode:sideways-rl;width:20px;height:20px" data-expected-width="20"></div>"#,
        CHECK,
        "writing mode",
    );
}

#[test]
fn seeded_revealed_atomic_lines_keep_the_forced_break() {
    let page = r#"<style>
        #t {display:none;position:relative;font-size:20px;line-height:0}
        span {display:inline-block;width:20px;height:20px}
        </style><div id="t" data-expected-height="40">
        <span data-offset-y="0"></span><br><span data-offset-y="20"></span>
        </div>"#;
    let script = r#"<script>document.body.offsetTop;
        document.getElementById('t').style.display = 'block';
        checkLayout('#t');</script>"#;
    admit(page, script);
}

#[test]
fn scripted_display_changes_require_stable_text_owners_and_child_order() {
    for (from, to) in [("block", "flex"), ("flex", "block")] {
        let page = format!(
            r#"{AHEM}<div id="t" style="display:{from};font:20px/1 Ahem" data-expected-height="20">X</div>"#
        );
        let script = format!(
            r#"<script>document.fonts.ready.then(() => {{
            document.body.offsetTop;
            document.getElementById('t').style.display = '{to}';
            checkLayout('#t');
        }});</script>"#
        );
        admit(&page.replace(from, to), READY);
        refuse(&page, &script, "script dynamic structure");
    }
    let page = r#"<style>
        #t {position:relative}
        #s {display:none;font-size:20px;line-height:0}
        span {display:inline-block;width:20px;height:20px}
        </style><div id="t" data-expected-height="50">
        <div style="height:10px"></div>
        <div id="s"><span data-offset-y="10"></span><br><span data-offset-y="30"></span></div>
        </div>"#;
    let script = r#"<script>document.body.offsetTop;
        document.getElementById('s').style.display = 'block';checkLayout('#t');</script>"#;
    admit(&page.replace("display:none", "display:block"), CHECK);
    admit(page, script);
}

#[test]
fn seeded_forced_breaks_between_atomic_inlines_preserve_lines() {
    let page = r#"<style>
        #t {position:relative; font-size:20px; line-height:0}
        span {display:inline-block; width:20px; height:20px}
        </style><div id="t" data-expected-height="40">
        <span data-offset-y="0"></span><br><span data-offset-y="20"></span>
        </div>"#;
    admit(page, CHECK);
    for replacement in ["<br><br>", "<br clear=both>", "X<br>"] {
        refuse(&page.replace("<br>", replacement), CHECK, "br context");
    }
    refuse(
        &page.replace("font-size:20px", "font-size:0.5px"),
        CHECK,
        "br context",
    );
    refuse(
        &page.replace("line-height:0", "line-height:1"),
        CHECK,
        "br context",
    );
    refuse(
        &page.replace("height:20px", "height:5px"),
        CHECK,
        "br context",
    );
}

#[test]
fn seeded_horizontal_baseline_groups_use_parallel_lines_or_border_boxes() {
    for (layout, axis, vertical) in [
        ("display:flex", "align-items", false),
        (
            "display:grid;grid-auto-flow:column;grid-template-rows:100px",
            "align-items",
            false,
        ),
        ("display:flex;flex-direction:column", "align-items", true),
        (
            "display:grid;grid-template-columns:100px",
            "justify-items",
            true,
        ),
    ] {
        let (parent, child, synthesized) = if vertical {
            ("vertical-lr", "vertical-lr", 8)
        } else {
            ("horizontal-tb", "vertical-rl", 16)
        };
        for (preference, top, shared) in [("first", 0, 20), ("last", 40, 80)] {
            let other = shared - synthesized;
            let page = format!(
                r#"<style>
                #t {{{layout};{axis}:{preference} baseline;position:relative;writing-mode:{parent};height:100px;width:200px;line-height:0}}
                span {{display:inline-block;width:1em;height:1em}}
                </style><div id="t">
                <div style="writing-mode:horizontal-tb;font-size:20px;padding-bottom:10px;margin-bottom:10px" data-offset-y="{top}"><span></span><br><span></span></div>
                <div style="writing-mode:{child};font-size:16px" data-offset-y="{other}"><span></span><br><span></span></div>
                </div>"#
            );
            admit(&page, CHECK);
            admit(
                &page.replace("position:relative", "position:relative;direction:rtl"),
                CHECK,
            );
        }
    }
}

#[test]
fn seeded_grid_horizontal_baseline_sizes_auto_rows_and_excludes_cycles() {
    for (height, align, second, row, top, other) in [
        ("60px", "first", "first", 100, 40, 0),
        ("auto", "last", "last", 80, 20, 0),
        ("50%", "first", "first", 60, 0, 0),
        ("50%", "last", "last", 60, 0, 30),
        ("200%", "last", "last", 60, 0, 0),
        ("0;min-height:100%", "first", "first", 60, 0, 0),
        ("stretch", "first", "first", 60, 0, 0),
        ("0;min-height:stretch", "first", "first", 60, 0, 0),
        ("100px;max-height:stretch", "first", "first", 100, 0, 0),
        ("100px;max-height:100%", "first", "first", 100, 0, 0),
        ("50%;direction:rtl", "last", "last", 60, 0, 30),
        ("60px", "first", "last", 60, 0, 0),
    ] {
        let page = format!(
            r#"<style>
            #t {{display:grid;position:relative;align-items:{align} baseline;grid-template-columns:150px 150px;line-height:0}}
            span {{display:inline-block;width:1em;height:1em}}
            </style><div id="t" data-expected-height="{row}">
            <div style="font-size:20px;padding-bottom:10px;margin-bottom:10px" data-offset-y="{top}"><span></span><br><span></span></div>
            <div style="writing-mode:vertical-lr;font-size:60px;height:{height};align-self:{second} baseline" data-offset-y="{other}"><span></span><br><span></span></div>
            </div>"#
        );
        admit(&page, CHECK);
    }
}

#[test]
fn synthesized_grid_baselines_depend_on_the_physical_height() {
    for (align, height, row, top) in [
        ("first", "50%", "auto", 0),
        ("first", "0;min-height:50%", "auto", 0),
        ("first", "50%;max-height:50%", "auto", 0),
        ("last", "200%", "auto", 0),
        ("first", "50%", "100px", 50),
    ] {
        let page = format!(
            r#"<div id="t" data-expected-height="100"
            style="display:grid;position:relative;grid-template-columns:150px 150px;grid-template-rows:{row};align-items:{align} baseline">
            <div style="writing-mode:vertical-rl;height:100px"></div>
            <div style="height:{height}" data-offset-y="{top}"></div></div>"#
        );
        admit(&page, CHECK);
    }
}

#[test]
fn seeded_orthogonal_baselines_preserve_min_content_and_track_limits() {
    for align in ["first baseline", "last baseline"] {
        for (track, height) in [
            ("min-content", 20),
            (
                "max-content",
                if align == "first baseline" { 20 } else { 60 },
            ),
            ("minmax(auto, 20px)", 20),
            ("fit-content(20px)", 20),
            ("minmax(auto, 10px)", 10),
        ] {
            let page = format!(
                r#"{AHEM}<div id="t" data-expected-height="{height}"
                style="display:grid;grid-template-columns:100px;grid-template-rows:{track};align-items:{align};font:20px/1 Ahem">
                <div style="writing-mode:vertical-lr">A B</div></div>"#
            );
            admit(&page, READY);
        }
    }
}

#[test]
fn horizontal_baseline_groups_size_auto_columns_in_vertical_grids() {
    for (align, height, size, first, second) in [
        ("first", "60px", 70, 10, 0),
        ("last", "60px", 70, 0, 10),
        ("first", "50%", 60, 0, 0),
        ("last", "200%", 60, 0, 0),
    ] {
        let page = format!(
            r#"<style>
            #t {{display:grid;position:relative;writing-mode:vertical-lr;grid-template-rows:150px 150px;justify-items:{align} baseline;line-height:0}}
            span {{display:inline-block;width:1em;height:1em}}
            </style><div id="t" data-expected-height="{size}">
            <div style="writing-mode:horizontal-tb;font-size:20px;padding-bottom:10px;margin-bottom:10px" data-offset-y="{first}"><span></span><br><span></span></div>
            <div style="height:{height}" data-offset-y="{second}"></div>
            </div>"#
        );
        admit(&page, CHECK);
    }
}

#[test]
fn hidden_children_precede_anonymous_text_in_flex() {
    let page = format!(
        r#"{AHEM}<div id="t" style="display:flex;position:relative;font:20px/1 Ahem" data-expected-height="20"><div id="s" style="display:none;width:10px;height:10px" data-offset-x="0"></div>X</div>"#
    );
    let script = r#"<script>document.fonts.ready.then(() => {
        document.body.offsetTop; document.getElementById('s').style.display = 'block';checkLayout('#t');
        });</script>"#;
    admit(&page, script);
}

#[test]
fn text_owner_style_must_match_before_a_scripted_relayout() {
    let page = format!(
        r#"{AHEM}<div id="t" style="display:flex;font:20px/1 Ahem" data-expected-height="20">X<span>Y</span></div>"#
    );
    let script = r#"<script>document.fonts.ready.then(() => {
        document.body.offsetTop; document.getElementById('t').style.display = 'block';checkLayout('#t');
        });</script>"#;
    admit(&page.replace("display:flex", "display:block"), READY);
    refuse(&page, script, "script dynamic structure");
}

#[test]
fn cyclic_baseline_fallback_uses_the_physical_edge() {
    for (align, offset) in [("first", 0), ("last", 50)] {
        let page = format!(
            r#"<div id="t" style="display:grid;position:relative;height:100px;writing-mode:vertical-lr;direction:rtl;
            grid-template-columns:auto;justify-items:{align} baseline">
            <div style="writing-mode:horizontal-tb;height:50%" data-offset-y="{offset}"></div></div>"#
        );
        admit(&page, CHECK);
    }
}

#[test]
fn flexible_tracks_exclude_cyclic_baselines_at_a_definite_height() {
    for (track, offset) in [("minmax(0px,1fr)", 0), ("100px", 10)] {
        let page = format!(
            r#"<div id="t" style="display:grid;position:relative;height:100px;
            grid-template-columns:100px 100px;grid-template-rows:{track};align-items:baseline">
            <div style="writing-mode:vertical-lr;height:60px"></div>
            <div style="height:50%" data-offset-y="{offset}"></div></div>"#
        );
        admit(&page, CHECK);
    }
}

#[test]
fn revised_ratio_columns_update_synthesized_baselines() {
    for align in ["first", "last"] {
        for (margin, height, offset) in [("0", 100, 40), ("3px 0 7px", 110, 43)] {
            let page = format!(
                r#"<div id="t" data-expected-height="{height}" style="display:grid;position:relative;
                writing-mode:vertical-lr;grid-template-rows:100px 100px;justify-items:{align} baseline">
                <div style="aspect-ratio:1/1;width:100%;margin:{margin}"></div>
                <div style="height:20px" data-offset-y="{offset}"></div></div>"#
            );
            admit(&page, CHECK);
        }
    }
}

#[test]
fn baseline_shims_preserve_each_intrinsic_contribution() {
    for align in ["first", "last"] {
        for (sibling, column) in [(0, 40), (40, 50), (80, 80)] {
            let page = format!(
                r#"<div id="t" style="display:grid;position:relative;height:160px;writing-mode:vertical-lr;
                justify-items:{align} baseline;grid-template-columns:max-content 1fr;grid-template-rows:100px 100px">
                <div style="display:grid;grid-template-columns:minmax(20px,60px)"></div>
                <div style="grid-column:1;grid-row:2;height:{sibling}px"></div>
                <div style="grid-column:2;grid-row:1;justify-self:start" data-offset-y="{column}"></div></div>"#
            );
            admit(&page, CHECK);
        }
    }
}

#[test]
fn baseline_shims_preserve_authored_and_scroll_minima() {
    for (grid, second) in [
        (
            "grid-template-columns:100px 100px;grid-template-rows:1fr 0px;align-items:first baseline",
            "grid-row:2",
        ),
        (
            "writing-mode:vertical-lr;grid-auto-flow:column;grid-template-rows:100px 100px;
            grid-template-columns:1fr 0px;justify-items:first baseline",
            "grid-column:2;justify-self:start",
        ),
    ] {
        for (rule, expected) in [
            ("min-height:0", 10),
            ("min-height:25px", 25),
            ("overflow:hidden", 10),
            ("height:20px;min-height:0", 60),
            ("height:20px;min-height:min-content", 60),
            ("height:20px;min-height:min-content;overflow:hidden", 60),
            ("height:20px;max-height:max-content", 60),
            ("min-height:min-content", 10),
            ("", 60),
        ] {
            let page = format!(
                r#"{AHEM}<div id="t" style="position:relative;display:grid;height:10px;font:20px/1 Ahem;{grid}">
                <div style="writing-mode:horizontal-tb;min-height:0;line-height:100px">X</div>
                <div style="writing-mode:horizontal-tb;{rule}">X</div>
                <div style="{second}" data-offset-y="{expected}"></div></div>"#
            );
            admit(&page, READY);
        }
    }
}

#[test]
fn specified_grid_minimum_limits_a_baseline_item_in_a_flexible_row() {
    let page = r#"<div id="t" style="display:grid;position:relative;height:100px;
        grid-template-rows:1fr 1fr;align-items:baseline">
        <div style="height:10px;min-height:80px"></div>
        <div data-offset-y="80"></div></div>"#;
    admit(page, CHECK);
}

#[test]
fn ratio_column_baselines_resolve_percentage_margins_only_at_placement() {
    for (margin, column) in [("30%", 160), ("48px", 178)] {
        let page = format!(
            r#"<div id="t" style="position:relative;display:grid;writing-mode:vertical-lr;
            height:300px;grid-template-rows:100px 100px;grid-template-columns:max-content 1fr;justify-items:baseline">
            <div style="width:100px;aspect-ratio:1/1;margin-top:{margin}"></div>
            <div style="grid-row:2;grid-column:1;height:160px"></div>
            <div style="grid-column:2;justify-self:start" data-offset-y="{column}"></div></div>"#
        );
        admit(&page, CHECK);
    }
}

#[test]
fn baseline_adjusts_the_measured_preference_with_intrinsic_bounds() {
    for minimum in ["auto", "min-content", "max-content"] {
        let page = format!(
            r#"<div id="t" style="position:relative;display:grid;height:10px;
            grid-template-columns:100px 100px;grid-template-rows:1fr 0px;align-items:baseline">
            <div style="height:40px"></div>
            <div style="display:flex;height:20px;min-height:{minimum}"><div style="height:10px"></div></div>
            <div style="grid-row:2" data-offset-y="50"></div></div>"#
        );
        admit(&page, CHECK);
    }
}

#[test]
fn intrinsic_minima_distinguish_inline_and_block_grid_tracks() {
    for (track, dimension, attr, offset) in
        [("columns", "width", "x", 60), ("rows", "height", "y", 10)]
    {
        for limit in ["min-content", "max-content", "fit-content"] {
            let page = format!(
                r#"<div id="t" style="position:relative;display:grid;width:10px;height:10px;
                grid-template-{track}:1fr 0px">
                <div style="min-{dimension}:{limit}"><div style="width:60px;height:60px"></div></div>
                <div data-offset-{attr}="{offset}"></div></div>"#
            );
            admit(&page, CHECK);
        }
    }
}

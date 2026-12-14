use super::*;

#[test]
fn seeded_normal_flow_sibling_sizes_do_not_need_the_preceding_line_metrics() {
    let page = r#"<p>Leading text</p><div id="t" style="width:80px"><div style="padding-top:25%" data-expected-height="20"></div></div>"#;
    admit(page, CHECK);
    let resize = r#"<script>document.body.offsetTop; document.getElementById('t').style.width = '120px'; checkLayout('#t');</script>"#;
    let changed = fixture(page, resize, crate::seeds::HARNESS);
    assert!(matches!(changed.outcome, Outcome::Differs(d) if d.got == "30"));
    assert!(changed.html.unwrap().contains(">Leading text</p>"));
    admit(&page.replace("\"20\"", "\"30\""), resize);

    // A float also has an independent size. Its position still depends on the text.
    let floated = page.replace("width:80px", "float:left;width:80px");
    admit(&floated, CHECK);
    for unsafe_page in [
        page.replace("<p>", "<pre>").replace("</p>", "</pre>"),
        page.replace("<p>", "<p data-expected-height=\"12\">"),
        page.replace("<p>", "<p dir=\"rtl\">"),
        format!(r#"<body data-expected-height="40">{page}"#),
        format!("<style>body {{ width: max-content }}</style>{page}"),
        format!("<style>p {{ float: left }}</style>{page}"),
        format!("<style>body::before {{ content:''; display:block }}</style>{page}"),
        page.replace("Leading text", "<span>Leading text</span>"),
        page.replace("</p>", "</p>more text"),
        page.replace("</p>", "</p><span></span>"),
        floated.replace("data-expected-height", "data-offset-y"),
        format!("{floated}<div></div>"),
        page.replace("width:80px", "position:absolute;width:80px"),
        page.replace("data-expected-height", "data-offset-y"),
        page.replace("data-expected-height", "data-expected-client-height"),
    ] {
        refuse(&unsafe_page, CHECK, "font");
    }
    for change in [
        "document.getElementById('t').setAttribute('data-total-y','20')",
        "document.getElementById('t').style.position = 'absolute'",
        "document.body.style.width = '120px'",
    ] {
        let script = format!("<script>{change}; checkLayout('#t');</script>");
        refuse(page, &script, "font");
    }
}

#[test]
fn seeded_block_margin_trim_follows_adjoining_edges() {
    let page = r#"<div id="t" style="margin-trim:block; border:1px solid; position:relative"
        data-expected-height="39">
      <div style="margin-block:19px 7px; height:10px" data-offset-y="0"></div>
      <div style="margin-block:5px 24px; border:1px solid" data-offset-y="17">
        <div style="height:10px; margin-bottom:8px"></div>
      </div>
      <div style="margin-block:9px -12px; height:0" data-offset-y="37">
        <div style="margin-block:-30px 41px" data-offset-y="37"></div>
      </div>
    </div>"#;
    admit(page, CHECK);
    let untrimmed = fixture(
        &page.replace("margin-trim:block", "margin-trim:none"),
        CHECK,
        crate::seeds::HARNESS,
    );
    assert!(matches!(untrimmed.outcome, Outcome::Differs(_)));
}

#[test]
fn seeded_trim_preserves_computed_margins_across_relayout() {
    let page = r#"<div id="t" style="border:1px solid;margin-trim:block-end" data-expected-height="32">
      <div style="margin-block:20px 8px;height:10px"
           data-expected-margin-top="20" data-expected-margin-bottom="8"></div>
    </div>"#;
    admit(
        page,
        r#"<script>
          checkLayout('#t', false);
          t.style.marginTrim = 'block-start';
          t.setAttribute('data-expected-height', '20');
          checkLayout('#t', false);
          t.style.marginTrim = 'none';
          t.setAttribute('data-expected-height', '40');
          checkLayout('#t');
        </script>"#,
    );
}

#[test]
fn seeded_trim_refuses_unmodelled_edges() {
    refuse(
        r#"<body style="margin-trim:block-start"><br><div id="t" style="height:5px;margin-top:30px" data-expected-margin-top="30"></div>"#,
        CHECK,
        "margin-trim forced break",
    );
    refuse(
        r#"<style>#t::before {content:'';display:block;height:10px;margin-top:20px}</style>
        <div id="t" style="border:1px solid;margin-trim:block-start" data-expected-height="12"></div>"#,
        r#"<script>checkLayout('#t',false); t.style.marginTrim='none'; t.setAttribute('data-expected-height','32'); checkLayout('#t');</script>"#,
        "margin-trim generated box",
    );
    refuse(
        r#"<div id="t" style="margin-trim:block" data-expected-height="0"><div style="height:20%"></div></div>"#,
        CHECK,
        "margin-trim requires layout",
    );
}

#[test]
fn seeded_stretch_fallbacks_follow_the_size_cascade() {
    let page = |style: &str| {
        format!(
            r#"<div style="display:flex;align-items:start"><div id="t" style="{style}" data-expected-height="60"></div><div style="height:60px"></div></div>"#
        )
    };
    admit(
        &page("height:-moz-available!important;height:-webkit-fill-available;height:stretch"),
        CHECK,
    );
    admit(&page("block-size:-webkit-fill-available"), CHECK);
    admit(
        r#"<div style="height:90px"><div id="t" style="height:60px;height:-moz-available!important" data-expected-height="60"></div></div>"#,
        CHECK,
    );
    refuse(
        &page("height:60px"),
        r#"<script>document.body.offsetTop; document.getElementById('t').style.height = '-moz-available'; checkLayout('#t');</script>"#,
        "value height",
    );
    refuse(&page("height:-unknown-available"), CHECK, "value height");
    refuse(
        &page("flex-basis:-webkit-fill-available"),
        CHECK,
        "value flex-basis",
    );
}

#[test]
fn seeded_replaced_client_sizes_between_anonymous_blocks() {
    let page = r#"Before<div style="width:240px" data-expected-client-width="240"><svg id="t" viewBox="0 0 4 1" data-expected-client-width="240" data-expected-client-height="60"></svg></div>After"#;
    admit(page, CHECK);
    for changed in [
        page.replace("id=\"t\"", "id=\"t\" data-offset-y=\"8\""),
        page.replace("div style", "div data-expected-client-height=\"60\" style"),
        page.replace("width:240px", "float:left;width:240px"),
        page.replace("width:240px", "display:inline-block;width:240px"),
        page.replace("width:240px", "position:relative;width:240px"),
        page.replace("width:240px", "height:70px;overflow:auto;width:240px"),
        page.replace("<svg", "Text<svg"),
        format!("<body style='width:340px'>{page}"),
        format!("<body data-expected-client-height='60'>{page}"),
    ] {
        refuse(&changed, CHECK, "font");
    }
}

#[test]
fn seeded_svg_dimensions_precede_viewbox_ratio() {
    for style in ["width:max-content", "height:auto"] {
        admit(
            &format!(
                r#"<div style="width:max-content"><svg id="t" width="60" height="30" viewBox="0 0 4 1" style="display:block;{style}" data-expected-client-width="60" data-expected-client-height="30"></svg></div>"#
            ),
            CHECK,
        );
    }
    admit(
        r#"<div><svg id="t" height="30" viewBox="0 0 4 1" style="display:block;width:max-content" data-expected-client-width="120" data-expected-client-height="30"></svg></div>"#,
        CHECK,
    );
}

#[test]
fn seeded_svg_flex_base_uses_the_inner_offer() {
    for (style, width, height) in [
        ("flex:none", 224, 59),
        ("flex:0 1 auto", 144, 39),
        ("flex:0 1 auto;overflow:visible", 224, 59),
    ] {
        admit(
            &format!(
                r#"<div style="width:240px;display:flex;align-items:flex-start"><svg id="t" viewBox="0 0 4 1" style="margin:5px;border:3px solid;padding:2px;{style}" data-expected-client-width="{width}" data-expected-client-height="{height}"></svg><div style="flex:none;width:80px"></div></div>"#
            ),
            CHECK,
        );
    }
}

#[test]
fn seeded_inline_replaced_offer_excludes_margins() {
    admit(
        r#"<div style="width:240px;line-height:0"><svg id="t" viewBox="0 0 4 1" style="margin:5px;border:3px solid;padding:2px" data-expected-client-width="224" data-expected-client-height="59"></svg></div>"#,
        CHECK,
    );
}

#[test]
fn seeded_ratio_only_svg_contribution_and_used_size() {
    for keyword in ["min-content", "max-content", "fit-content"] {
        let page = |style: &str, width: i32| {
            format!(
                r#"<div style="width:240px;line-height:0"><svg id="t" viewBox="0 0 4 1" style="{style}" data-expected-client-width="{width}" data-expected-client-height="{}"></svg></div>"#,
                width / 4
            )
        };
        admit(&page(&format!("width:{keyword}"), 240), CHECK);
        admit(&page(&format!("height:{keyword}"), 240), CHECK);
        admit(
            &page(&format!("height:80px;max-height:{keyword}"), 240),
            CHECK,
        );
        admit(
            &page(
                &format!("height:20px;min-height:{keyword};max-width:100px"),
                100,
            ),
            CHECK,
        );
        admit(
            &page(&format!("width:400px;max-width:{keyword}"), 400),
            CHECK,
        );
        admit(
            &page(&format!("width:400px;height:30px;max-width:{keyword}"), 120),
            CHECK,
        );
    }
    admit(
        r#"<div style="width:max-content;line-height:0"><svg id="t" viewBox="0 0 4 1" data-expected-client-width="0" data-expected-client-height="0"></svg></div>"#,
        CHECK,
    );
}

#[test]
fn seeded_flex_width_updates_inside_an_unchanged_parent() {
    let page = r#"<div id="t" style="display:flex;width:max-content" data-expected-width="30">
        <div id="child" style="width:10px" data-expected-width="25"></div>
        <div style="width:5px"></div></div>"#;
    let script = r#"<script>
        child.style.width = "15px";
        child.offsetWidth;
        child.style.width = "25px";
        checkLayout('#t');
    </script>"#;
    admit(page, script);
}

#[test]
fn seeded_flex_intrinsic_widths_follow_grouped_size_changes() {
    let page = r#"<style>.box { display:flex; width:300px }</style>
        <div class="box" data-expected-width="60"><div style="width:60px"></div></div>
        <div class="box" data-expected-width="90"><div style="width:90px"></div></div>"#;
    let script = r#"<script>
        document.body.offsetHeight;
        for (const box of document.querySelectorAll(".box"))
            box.style.width = "max-content";
        checkLayout(".box");
    </script>"#;
    admit(page, script);
    for invalid in [
        script.replace("box.style", "other.style"),
        script.replace("document.body", "missing"),
        script.replace(".box", "[style]"),
        script.replace("width =", "padding ="),
        script.replace("max-content", "invalid"),
        script.replace("box", "document"),
        script.replace("box", "while"),
        script.replace("checkLayout", "box.style.height = '1px'; checkLayout"),
        script.replace("checkLayout", "for (;;) {} checkLayout"),
        script.replace("checkLayout(\".box\")", "checkLayout(\".other\")"),
    ] {
        refuse(page, &invalid, "script");
    }
    refuse(
        &format!("<style>[style] {{ height:10px }}</style>{page}"),
        script,
        "script",
    );
    refuse(
        &page.replace("class=", r#"style="width:5px!important" class="#),
        script,
        "script",
    );
}

#[test]
fn seeded_flex_line_sizes_follow_each_forced_layout_in_a_group() {
    let page = r#"<div class="box" style="display:flex;width:max-content" data-expected-width="30">
        <div style="width:10px"></div><div style="width:5px"></div></div>"#;
    let script = r#"<script>
        for (const box of document.querySelectorAll(".box")) {
            box.offsetWidth;
            box.firstElementChild.style.width = "15px";
            box.offsetWidth;
            box.firstElementChild.style.width = "25px";
        }
        checkLayout(".box");
    </script>"#;
    admit(page, script);
    refuse(r#"<div class="box"></div>"#, script, "script");
    refuse(
        page,
        &script.replace("box.offsetWidth;", "box.remove();"),
        "script",
    );
}

#[test]
fn seeded_flex_size_loop_keeps_document_order_and_bounds_work() {
    use crate::{
        document::Document,
        mutations::{ElementRef, ScriptAction},
        seeds::{fixture_files, HARNESS},
    };
    let item = |id| format!(r#"<div class="box"> <div id="{id}"></div></div>"#);
    let page = item("b") + &item("a");
    let script = r#"<script>
        for (const box of document.querySelectorAll(".box")) {
            box.offsetWidth;
            box.firstElementChild.style.height = "101px";
            box.offsetWidth;
            box.firstElementChild.style.height = "100px";
        }
        checkLayout(".box");
    </script>"#;
    let source = format!("<!doctype html>{HARNESS}{page}{script}");
    let html = scraper::Html::parse_document(&source);
    let doc = Document::parse(&html, &source, "seed.html", &fixture_files()).unwrap();
    let (check, changes) = doc.actions.split_last().unwrap();
    assert!(matches!(check, ScriptAction::Check { done: true, .. }));
    assert_eq!(changes.len(), 8);
    for (pair, (id, size)) in changes.chunks_exact(2).zip([
        ("b", "101px"),
        ("b", "100px"),
        ("a", "101px"),
        ("a", "100px"),
    ]) {
        let [ScriptAction::ForceLayout, ScriptAction::SetStyle {
            target: ElementRef::Index(idx),
            prop,
            value,
        }] = pair
        else {
            panic!("each size change follows a layout read")
        };
        assert_eq!(doc.elements[*idx].attrs["id"], id);
        assert_eq!((prop.as_str(), value.as_str()), ("height", size));
    }
    refuse(
        &r#"<div class="box"><div></div></div>"#.repeat(64),
        script,
        "script",
    );
}

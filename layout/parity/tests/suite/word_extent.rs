//! An undecorated inline around a single word exposes the line's positive
//! reach (CSS 2 §9.4.2, CSS Overflow 3 §2.2). Every original observation
//! must survive inserting the inline.
use super::attribution::{self, Attribution, Browser, Drawn, Measured, Reading};
use super::extent_edge::property;
use super::scroll_size::{judge, units, Recorded, Scroll, Site};
use std::cmp::Ordering;
use std::collections::HashMap;

pub(super) struct Word {
    pub(super) owner: u32,
    pub(super) text: u32,
    pub(super) inline: u32,
    pub(super) page: String,
}

fn controls(d: &Drawn, original: &HashMap<u32, Measured>, result: &Attribution) -> Vec<Word> {
    let Some((owner, 0)) = attribution::pending_extent(d, result) else {
        return Vec::new();
    };
    let nodes = &d.case.nodes;
    let Some(box_) = nodes.iter().find(|node| node.id == owner) else {
        return Vec::new();
    };
    if original[&owner].rects != 1 || property(&box_.css, "flex-direction") == Some("row-reverse") {
        return Vec::new();
    }
    let inline = nodes.iter().map(|n| n.id).max().unwrap() + 1;
    let mut out = Vec::new();
    for n in nodes {
        let own = n.id == owner;
        let display = property(&n.css, "display").unwrap_or("block");
        let flex_item = own && display == "flex";
        if !(own || n.parent == Some(owner))
            || n.kind != "Text"
            || n.text.is_empty()
            || !n.text.bytes().all(|c| c.is_ascii_alphanumeric())
            || original[&n.id].rects != 1
            || (display != "block" && !flex_item)
            || property(&n.css, "column-count").is_some()
            || property(&n.css, "column-width").is_some()
            || !own
                && (original[&n.id].minimum.is_some()
                    || matches!(property(&n.css, "position"), Some("absolute" | "fixed")))
        {
            continue;
        }
        let needle = format!(" id=\"n{}\" style=\"", n.id);
        let Some((_, rest)) = d.page.split_once(&needle) else {
            continue;
        };
        let Some((_, body)) = rest.split_once("\">") else {
            continue;
        };
        if !body
            .strip_prefix(&n.text)
            .is_some_and(|tail| tail.starts_with("</div>"))
        {
            continue;
        }
        let start = d.page.len() - body.len();
        let mut page = d.page.clone();
        let mark = format!("<span id=\"n{inline}\">{}</span>", n.text);
        // A flex container blockifies the wrapper in place of its anonymous
        // text item (CSS Flexbox §4). Measure the inline inside that item.
        let mark = if flex_item {
            format!("<span>{mark}</span>")
        } else {
            mark
        };
        page.replace_range(start..start + n.text.len(), &mark);
        out.push(Word {
            owner,
            text: n.id,
            inline,
            page,
        });
    }
    out
}

impl Word {
    pub(super) fn end(
        &self,
        before: &HashMap<u32, Measured>,
        after: &HashMap<u32, Measured>,
    ) -> Option<(f64, f64)> {
        if after.len() != before.len() + 1 || before.iter().any(|(id, b)| after.get(id) != Some(b))
        {
            return None;
        }
        let owner = before.get(&self.owner)?;
        let b = owner.frame?;
        let mark = after.get(&self.inline)?;
        let r = mark.frame.filter(|_| mark.rects == 1)?;
        let extent = r[0] + r[2] - b[0] - owner.border[3];
        (r[2] > 0.
            && r[3] > 0.
            && r[1] + r[3] > b[1]
            && extent > b[2] - owner.border[3] - owner.border[1]
            && owner.scroll[0].fract() == 0.
            && units(extent).is_some_and(|extent| {
                let read = Recorded::Getter(owner.scroll[0] as i64);
                judge(Site::WordEnd, read, extent, None).scroll
                    != Scroll::Differs(Ordering::Greater)
            }))
        .then_some((extent, r[2]))
    }
}

pub(super) fn observe(
    browser: &mut Browser,
    drawn: &[Drawn],
    measured: &[HashMap<u32, Measured>],
    results: &mut [Attribution],
) -> Result<(), String> {
    let words: Vec<_> = drawn
        .iter()
        .enumerate()
        .flat_map(|(i, d)| {
            controls(d, &measured[i], &results[i])
                .into_iter()
                .map(move |word| (i, word))
        })
        .collect();
    if words.is_empty() {
        return Ok(());
    }
    let pages = words
        .iter()
        .map(|(_, word)| word.page.clone())
        .collect::<Vec<_>>();
    for ((i, word), after) in words.into_iter().zip(browser.measure(&pages)?) {
        if attribution::pending_extent(&drawn[i], &results[i]).is_none() {
            continue;
        }
        let Some((extent, width)) = word.end(&measured[i], &after) else {
            continue;
        };
        let getter = measured[i][&word.owner].scroll[0] as u32;
        let why = format!(
            "positive scroll end at or beyond #{} word of width {width}; getter {getter}",
            word.text
        );
        attribution::distinguish_extent(
            &drawn[i],
            &mut results[i],
            word.owner,
            0,
            extent,
            Reading::BorderMinimum(getter),
            why,
        );
    }
    Ok(())
}

#[test]
fn an_inline_that_moves_an_original_box_gives_no_observation() {
    fn rect(x: f64, w: f64) -> Measured {
        Measured {
            frame: Some([x, 0., w, 10.]),
            scroll: [85., 10.],
            minimum: None,
            offset: None,
            border: [0.; 4],
            rects: 1,
            pieces: vec![],
        }
    }
    let word = Word {
        owner: 1,
        text: 2,
        inline: 3,
        page: String::new(),
    };
    let before = HashMap::from([(1, rect(10., 35.)), (2, rect(20., 20.))]);
    let mut after = before.clone();
    after.insert(3, rect(20., 75.25));
    assert_eq!(word.end(&before, &after), Some((85.25, 75.25)));
    after.get_mut(&2).unwrap().frame.as_mut().unwrap()[0] += 1. / 64.;
    assert_eq!(word.end(&before, &after), None);
}

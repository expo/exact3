//! CSS Flexbox §4 puts each text run in an anonymous flex item. An unstyled
//! span exposes that item's block end. Every original box, fragment and
//! scroll reading must survive replacing the anonymous item.
use super::{
    attribution::{Browser, Measured},
    departures,
    extent_edge::property,
    Case,
};
use std::collections::HashMap;

pub(super) fn within_getter(reach: f64, getter: f64) -> bool {
    use super::scroll_size::{judge, units, Recorded, Scroll, Site};
    getter.fract() == 0.
        && units(reach).is_some_and(|extent| {
            judge(
                Site::AnonymousEnd,
                Recorded::Getter(getter as i64),
                extent,
                None,
            )
            .scroll
                != Scroll::Differs(std::cmp::Ordering::Greater)
        })
}

pub(super) fn block_end(
    browser: &mut Browser,
    case: &Case,
    page: &str,
    boxes: &HashMap<u32, Measured>,
    owner: u32,
) -> Option<(f64, u64, String)> {
    let container = case.nodes.iter().find(|n| n.id == owner)?;
    if property(&container.css, "display") != Some("flex")
        || property(&container.css, "flex-direction") == Some("column-reverse")
    {
        return None;
    }
    let b = &boxes[&owner];
    let border = b.frame.filter(|_| b.rects == 1)?;
    let mark = case.nodes.iter().map(|n| n.id).max()? + 1;
    let mut best = None;
    for n in &case.nodes {
        if n.id != owner && n.parent != Some(owner)
            || n.text.is_empty()
            || property(&n.css, "display") != Some("flex")
            || n.id != owner
                && (boxes[&n.id].minimum.is_some()
                    || matches!(property(&n.css, "position"), Some("absolute" | "fixed")))
            || case.nodes.iter().any(|child| child.parent == Some(n.id))
            || !n
                .text
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || c == b' ')
        {
            continue;
        }
        let needle = format!(r#" id="n{}" style=""#, n.id);
        let rest = page.split_once(&needle)?.1.split_once("\">")?.1;
        if !rest
            .strip_prefix(&n.text)
            .is_some_and(|s| s.starts_with("</div>"))
        {
            continue;
        }
        let start = page.len() - rest.len();
        let text = mark + 1;
        let edge = mark + 2;
        let inline = format!("<span id=\"n{text}\">{}</span>", n.text);
        let point=format!("<span id=\"n{edge}\" style=\"display:inline-block;width:0;height:0;vertical-align:bottom\"></span>");
        let controls = ["", point.as_str()].map(|end| {
            let mut control = page.to_owned();
            control.replace_range(
                start..start + n.text.len(),
                &format!("<span id=\"n{mark}\">{inline}{end}</span>"),
            );
            control
        });
        let measured = browser
            .measure(&controls)
            .expect("pinned item-end controls");
        let (before, after) = (&measured[0], &measured[1]);
        if before.len() != boxes.len() + 2
            || after.len() != before.len() + 1
            || boxes.iter().any(|(id, old)| before.get(id) != Some(old))
            || before.iter().any(|(id, old)| after.get(id) != Some(old))
        {
            continue;
        }
        let item = &before[&mark];
        let Some(r) = item.frame.filter(|_| item.rects == 1) else {
            continue;
        };
        let Some(last) = after[&edge].frame.filter(|e| e[2] == 0. && e[3] == 0.) else {
            continue;
        };
        // A stretched item can be shorter than its lines. A zero-size,
        // bottom-aligned inline reads the last line's block-end. The text
        // wrapper's fragment list must be identical with and without it.
        let reach = (r[1] + r[3]).max(last[1]) - border[1] - b.border[0];
        if r[2] > 0.
            && r[3] > 0.
            && r[0] + r[2] > border[0] + b.border[3]
            && reach > border[3] - b.border[0] - b.border[2]
            && within_getter(reach, b.scroll[1])
            && best.as_ref().is_none_or(|(end, _, _)| reach > *end)
        {
            best = Some((
                reach,
                departures::digest(&controls[1]),
                format!(
                    "{}\t{:016x}\t{:016x}\t{:?}\t{:?}\t{}\t{}",
                    n.id,
                    departures::digest(&controls[0]),
                    departures::digest(&controls[1]),
                    r,
                    last,
                    border[1] + b.border[0],
                    b.scroll[1]
                ),
            ));
        }
    }
    best
}

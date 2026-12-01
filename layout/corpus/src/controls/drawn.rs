//! Drawn paragraph inputs and their published geometry. The same node writes
//! the page and the solver tree, including anonymous text after an inline.
use super::inline::{harness, span};
use crate::{
    document::Node,
    engine::{face_metrics, read_seeded_for, Reading, Seeds},
    property::{Border, Extent, Property as P, Size},
};
use exact_layout::{Direction, Display, FloatSide, Position, WhiteSpace};
use serde_json::{json, Value};
use std::io::BufRead;

fn node(kind: char) -> Node {
    match kind {
        '[' => span(""),
        '{' => span("")
            .with(P::BorderLeft(Border(1)))
            .with(P::BorderRight(Border(1)))
            .with(P::BorderTop(Border(1)))
            .with(P::BorderBottom(Border(1))),
        '(' => span("")
            .with(P::PaddingLeft(Extent::Px(5)))
            .with(P::PaddingRight(Extent::Px(3))),
        '@' => span("")
            .with(P::Position(Position::Absolute))
            .with(P::Width(Size::Px(7)))
            .with(P::Height(Size::Px(5))),
        '%' => span("")
            .with(P::Float(FloatSide::Left))
            .with(P::Width(Size::Px(19)))
            .with(P::Height(Size::Px(16))),
        '!' => span("\n")
            .with(P::Display(Display::Contents))
            .with(P::WhiteSpace(WhiteSpace::Pre)),
        _ => unreachable!(),
    }
}

fn document(code: &str, width: u16, mode: usize, rtl: bool) -> Node {
    let mut stack = vec![Node::default()];
    for c in code.chars() {
        let parent = stack.last_mut().unwrap();
        match c {
            '[' | '{' | '(' => stack.push(node(c)),
            ']' | '}' | ')' => {
                let child = stack.pop().unwrap();
                stack.last_mut().unwrap().children.push(child);
            }
            '@' | '%' | '!' => parent.children.push(node(c)),
            _ => {
                let c = if c == '~' { '\u{ad}' } else { c };
                if parent.children.is_empty() {
                    parent.text.push(c);
                } else {
                    if parent.children.last().unwrap().display() != Display::Contents
                        || parent.children.last().unwrap().properties.len() != 1
                    {
                        parent
                            .children
                            .push(span("").with(P::Display(Display::Contents)));
                    }
                    parent.children.last_mut().unwrap().text.push(c);
                }
            }
        }
    }
    assert_eq!(stack.len(), 1);
    stack
        .pop()
        .unwrap()
        .with(P::Position(Position::Relative))
        .with(P::Width(Size::Px(width)))
        .with(P::FontSize(16))
        .with(P::LineHeight(16))
        .with(P::Direction(if rtl {
            Direction::Rtl
        } else {
            Direction::Ltr
        }))
        .with(P::WhiteSpace(
            [
                WhiteSpace::Normal,
                WhiteSpace::PreWrap,
                WhiteSpace::PreLine,
                WhiteSpace::Pre,
                WhiteSpace::BreakSpaces,
                WhiteSpace::Nowrap,
            ][mode],
        ))
}

fn observe(node: &Node) -> Result<Value, String> {
    let ink = std::rc::Rc::default();
    let source_lines = std::rc::Rc::default();
    let result = read_seeded_for(
        harness(),
        node,
        Seeds {
            glyphs: Some((0x2010, std::rc::Rc::clone(&ink))),
            source_lines: Some(std::rc::Rc::clone(&source_lines)),
            ..Seeds::default()
        },
    )?;
    let Reading::Frames(frames) = result else {
        return Err(format!("{result:?}"));
    };
    let mut boxes = Vec::new();
    for (frame, text) in frames.iter().zip(source_lines.borrow().iter()) {
        let mut reading = json!({});
        if let Some(f) = frame {
            if let Some(pieces) = &f.pieces {
                reading["pieces"] = json!(pieces);
            } else {
                reading["frame"] = json!(f.rect);
                reading["scroll"] = json!(f.scroll);
            }
        }
        if let Some(lines) = frame
            .as_ref()
            .and_then(|f| f.text.as_ref())
            .or(text.as_ref())
        {
            reading["lines"] = json!(lines);
        }
        boxes.push(reading);
    }
    let ascent = (face_metrics(16.).ascent * 64.) as i32;
    let mut glyphs: Vec<_> = ink
        .borrow()
        .iter()
        .map(|g| {
            [
                g.position.x.raw(),
                g.position.y.raw() - ascent,
                (g.glyph.advance * 64.).round() as i32,
                1024,
            ]
        })
        .collect();
    glyphs.sort_by_key(|r| (r[1], r[0]));
    Ok(json!({"boxes":boxes, "ink":glyphs}))
}

#[test]
#[ignore = "reads the paragraphs supplied by the draw"]
fn drawn_records() {
    for line in std::io::stdin().lock().lines() {
        let (code, width, mode, rtl): (String, u16, usize, bool) =
            serde_json::from_str(&line.unwrap()).unwrap();
        let node = document(&code, width, mode, rtl);
        let result = observe(&node).unwrap_or_else(|e| json!({"error":e}));
        println!("DRAW {}", json!([node.browser_html(), result]));
    }
}

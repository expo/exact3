use crate::document::Node;
use crate::geometry::{Frame, Frames};
use crate::{ranges::Corpus, scroll_hosts::OBSERVATION};
use serde_json::{json, Value};
use std::{
    io::{BufRead, BufReader, Write},
    path::Path,
    process::{Child, ChildStdin, ChildStdout, Command, Stdio},
};

pub struct Browser {
    child: Child,
    input: Option<ChildStdin>,
    output: BufReader<ChildStdout>,
}

impl Browser {
    #[cfg(test)]
    pub fn start() -> Result<Self, String> {
        Self::start_for(crate::ranges::LEGACY)
    }

    pub fn start_for(corpus: Corpus) -> Result<Self, String> {
        let current = corpus.current();
        let file = if corpus.captures_column_fragments() {
            "src/browser-columns.mjs"
        } else if current {
            "src/browser.mjs"
        } else {
            "src/browser-v2.mjs"
        };
        let script = Path::new(env!("CARGO_MANIFEST_DIR")).join(file);
        let mut child = Command::new("bun")
            .arg(script)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .map_err(|e| format!("start Bun for the pinned browser: {e}"))?;
        let input = child.stdin.take();
        let output = BufReader::new(child.stdout.take().unwrap());
        let mut browser = Self {
            child,
            input,
            output,
        };
        let expected = if current {
            OBSERVATION.trim_end()
        } else {
            "ready"
        };
        let startup = browser.line()?;
        if startup != expected {
            return Err(format!(
                "unexpected browser startup response {startup:?}; expected {expected:?}"
            ));
        }
        Ok(browser)
    }

    fn line(&mut self) -> Result<String, String> {
        let mut line = String::new();
        let n = self
            .output
            .read_line(&mut line)
            .map_err(|e| format!("read browser: {e}"))?;
        if n == 0 {
            return Err("browser exited before replying; see its diagnostic".into());
        }
        Ok(line.trim_end().to_owned())
    }

    fn request(&mut self, request: Value) -> Result<Value, String> {
        let input = self.input.as_mut().unwrap();
        writeln!(input, "{request}").map_err(|e| format!("write browser request: {e}"))?;
        serde_json::from_str(&self.line()?).map_err(|e| format!("invalid browser response: {e}"))
    }

    /// The browser's computed values of `names` for every authored box.
    #[cfg(test)]
    pub fn computed(
        &mut self,
        documents: &[&Node],
        names: &[&str],
    ) -> Result<Vec<Vec<Vec<Option<String>>>>, String> {
        let html: Vec<_> = documents.iter().map(|node| node.browser_html()).collect();
        let output = self.request(json!({ "documents": html, "names": names }))?;
        serde_json::from_value(output).map_err(|e| format!("invalid computed style: {e}"))
    }

    pub fn capture(&mut self, documents: &[&Node]) -> Result<Vec<Frames>, String> {
        self.capture_candidates(documents)?.into_iter().collect()
    }

    /// The documents with each percentage written as `calc()` of itself.
    #[cfg(test)]
    pub fn capture_percent_calc(&mut self, documents: &[&Node]) -> Result<Vec<Frames>, String> {
        self.capture_html(documents, true)?.into_iter().collect()
    }

    pub fn capture_candidates(
        &mut self,
        documents: &[&Node],
    ) -> Result<Vec<Result<Frames, String>>, String> {
        self.capture_html(documents, false)
    }

    fn capture_html(
        &mut self,
        documents: &[&Node],
        percent_calc: bool,
    ) -> Result<Vec<Result<Frames, String>>, String> {
        let html: Vec<_> = documents
            .iter()
            .map(|node| node.browser_html_as(percent_calc))
            .collect();
        let output = self.request(json!({ "documents": html }))?;
        let cases = output
            .as_array()
            .ok_or("browser did not return a document list")?;
        if cases.len() != documents.len() {
            return Err(format!(
                "browser returned {} of {} documents",
                cases.len(),
                documents.len()
            ));
        }
        cases
            .iter()
            .zip(documents)
            .map(|(case, document)| {
                if let Some(diagnostic) = case.as_str() {
                    return Ok(Err(format!(
                        "browser gutter observation disagrees with the host input: {diagnostic}"
                    )));
                }
                let boxes = case.as_array().ok_or("browser did not return a box list")?;
                if boxes.len() != document.count() {
                    return Err(format!(
                        "browser returned {} of {} boxes",
                        boxes.len(),
                        document.count()
                    ));
                }
                boxes
                    .iter()
                    .map(frame)
                    .collect::<Result<Frames, _>>()
                    .map(Ok)
            })
            .collect()
    }
}

pub(crate) fn frame(value: &Value) -> Result<Option<Frame>, String> {
    if value.is_null() {
        return Ok(None);
    }
    let units = |value: &Value, n: usize| -> Result<Vec<i32>, String> {
        let values = value
            .as_array()
            .ok_or("a browser frame field was not an array")?;
        if values.len() != n {
            return Err(format!("a browser frame field needs {n} integers"));
        }
        values
            .iter()
            .map(|v| v.as_i64().and_then(|n| i32::try_from(n).ok()))
            .collect::<Option<Vec<_>>>()
            .ok_or_else(|| "invalid layout unit in a browser frame".to_owned())
    };
    let rects = |value: Option<&Value>| -> Result<Option<Vec<[i32; 4]>>, String> {
        value
            .map(|list| {
                list.as_array()
                    .ok_or("a rectangle list was not an array")?
                    .iter()
                    .map(|r| units(r, 4).map(|r| [r[0], r[1], r[2], r[3]]))
                    .collect()
            })
            .transpose()
    };
    // The original harness sends four coordinates and two extents; the
    // current one sends an object with the frame, port, text and pieces.
    let Some(object) = value.as_object() else {
        let f = units(value, 6)?;
        return Ok(Some(Frame::new(
            [f[0], f[1], f[2], f[3]],
            [f[4], f[5]],
            None,
        )));
    };
    if let Some(key) = object
        .keys()
        .find(|k| !["f", "p", "t", "i", "c"].contains(&k.as_str()))
    {
        return Err(format!("unknown browser frame field {key}"));
    }
    let f = units(object.get("f").ok_or("a browser frame has no box")?, 6)?;
    let port = object.get("p").map(|p| units(p, 4)).transpose()?;
    let mut frame = Frame::new(
        [f[0], f[1], f[2], f[3]],
        [f[4], f[5]],
        port.map(|p| [p[0], p[1], p[2], p[3]]),
    );
    frame.text = rects(object.get("t"))?;
    frame.pieces = rects(object.get("i"))?;
    frame.fragments = rects(object.get("c"))?;
    Ok(Some(frame))
}

impl Drop for Browser {
    fn drop(&mut self) {
        drop(self.input.take());
        let _ = self.child.wait();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        document::control_document,
        engine::{read, Reading},
        geometry::compare,
        property::Property,
    };

    #[test]
    #[ignore = "requires the pinned browser and font"]
    fn browser_property_controls() {
        let mut browser = Browser::start().unwrap();
        let samples = Property::samples();
        let rows: Vec<_> = samples.iter().map(Property::declaration).collect();
        let supported = browser.request(json!({ "properties": rows })).unwrap();
        let support = supported.as_array().unwrap();
        assert_eq!(rows.len(), support.len());
        for ((row, supported), sample) in rows.iter().zip(support).zip(samples) {
            assert_eq!(
                supported.as_bool(),
                Some(sample.accepted_by_pinned_browser()),
                "unexpected browser admission for {row:?}"
            );
        }
        assert_eq!(rows.len(), 86);
    }

    #[test]
    #[ignore = "requires the pinned browser and font"]
    fn browser_accepts_every_generated_declaration() {
        use crate::{
            generate::generate,
            ranges::{seeds, Set},
        };
        use std::collections::BTreeSet;
        // Every generated declaration and every value the reducer can put in
        // its place.
        fn collect(node: &Node, rows: &mut BTreeSet<((&'static str, String), bool)>) {
            let mut pending = node.properties.clone();
            while let Some(property) = pending.pop() {
                pending.extend(property.simpler());
                rows.insert((
                    property.declaration(),
                    property.accepted_by_pinned_browser(),
                ));
            }
            for child in &node.children {
                collect(child, rows);
            }
        }
        let mut rows = BTreeSet::new();
        for set in [Set::Development, Set::HeldOut] {
            for seed in seeds(set) {
                collect(&generate(seed), &mut rows);
            }
        }
        assert!(rows.len() > 300, "failed to enumerate generated CSS");
        let mut browser = Browser::start().unwrap();
        let rows: Vec<_> = rows.into_iter().collect();
        for chunk in rows.chunks(256) {
            let properties: Vec<_> = chunk.iter().map(|(row, _)| row).collect();
            let support = browser
                .request(json!({ "properties": properties }))
                .unwrap();
            let support = support.as_array().unwrap();
            assert_eq!(support.len(), chunk.len());
            for ((row, expected), verdict) in chunk.iter().zip(support) {
                assert_eq!(
                    verdict.as_bool(),
                    Some(*expected),
                    "unexpected CSS parser admission for {row:?}"
                );
            }
        }
        let accepted = rows.iter().filter(|(_, accepted)| *accepted).count();
        println!(
            "Chrome accepted {accepted} of {} distinct generated declarations",
            rows.len()
        );
    }

    #[test]
    #[ignore = "requires the pinned browser and font"]
    fn browser_ahem_wraps_the_same_control_as_the_engine() {
        use crate::property::Size;
        let mut document = Node::default()
            .with(Property::Width(Size::Px(35)))
            .with(Property::FontSize(10))
            .with(Property::LineHeight(12));
        document.text = "XX XX".into();
        let expected = Browser::start()
            .unwrap()
            .capture(&[&document])
            .unwrap()
            .pop()
            .unwrap();
        let Ok(Reading::Frames(actual)) = read(&document) else {
            panic!("engine did not lay out Ahem")
        };
        assert_eq!(
            expected,
            vec![Some(Frame::new([0, 0, 2240, 1536], [35, 24], None))]
        );
        assert_eq!(actual, expected);
    }

    #[test]
    #[ignore = "requires the pinned browser and font"]
    fn browser_geometry_control() {
        let mut browser = Browser::start().unwrap();
        let document = control_document();
        let expected = browser.capture(&[&document]).unwrap().pop().unwrap();
        let Ok(Reading::Frames(actual)) = read(&document) else {
            panic!("engine did not lay out the control")
        };
        // Rectangles are relative to the page: the root's 7 px margin and its
        // 17-unit relative offset move every box.
        assert_eq!(expected[0].as_ref().unwrap().rect, [448, 17, 8640, 960]);
        assert_eq!(expected[0].as_ref().unwrap().scroll, [130, 15]);
        assert_eq!(expected[1].as_ref().unwrap().rect, [832, 145, 6465, 832]);
        assert_eq!(expected[3].as_ref().unwrap().scroll, [120, 0]);
        assert_eq!(expected[2], None);
        assert_eq!(expected[3].as_ref().unwrap().rect[3], 0);
        assert_eq!(
            compare(&expected, &actual),
            None,
            "{expected:?}\n{actual:?}"
        );
    }
    #[test]
    #[ignore = "requires the pinned browser and font"]
    fn browser_grid_block_size_keywords() {
        let mut docs = vec![];
        let mut labels = vec![];
        for host in ["flex", "absolute", "grid"] {
            for row in [
                "auto",
                "min-content",
                "max-content",
                "minmax(0,max-content)",
                "1fr",
            ] {
                for item in ["width:60px;aspect-ratio:3/2", "width:20px;line-height:12px"] {
                    labels.push((host, row, item));
                    for keyword in ["min-content", "max-content"] {
                        let (parent, child) = match host {
                            "flex" => (
                                "display:flex;flex-direction:column;height:7px".into(),
                                format!("flex:0 0 {keyword}"),
                            ),
                            "absolute" => (
                                "position:relative".into(),
                                format!("position:absolute;height:{keyword}"),
                            ),
                            _ => (
                                format!("display:grid;grid-template-rows:{keyword}"),
                                String::new(),
                            ),
                        };
                        docs.push(format!(r#"<div><div style="{parent}"><div data-box="0" style="display:grid;width:60px;grid-template-rows:{row} {row};{child}"><div data-box="1" style="{item}">aa aa aa</div><div data-box="2" style="height:7px"></div></div></div></div>"#));
                    }
                }
            }
        }
        let mut browser = Browser::start_for(crate::ranges::CORPORA[1]).unwrap();
        let measured = browser.request(json!({ "documents": docs })).unwrap();
        let pairs = measured.as_array().unwrap().chunks_exact(2);
        assert_eq!(pairs.len(), labels.len());
        for (pair, label) in pairs.zip(labels) {
            assert!(pair[0][0]["f"][3].as_i64().unwrap() > 0, "{label:?}");
            assert_eq!(pair[0], pair[1], "{label:?}");
        }
    }
}

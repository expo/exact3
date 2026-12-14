//! Inert runs for one complete service reply (LLP 1264.002 D1).

use crate::{block::BlockKind, pieces::flatten, style::analyze_with, Atoms, BOLD, CODE};

/// A text run without links, commands or presentation markup.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ReplyRun {
    /// Display as literal text, including any angle brackets.
    pub text: String,
    /// Use the strong weight.
    pub strong: bool,
    /// Use a fixed-pitch font.
    pub code: bool,
}

/// Convert up to 2,048 UTF-8 bytes into one to 32 runs using the Markdown reader.
///
/// Returns `None` before parsing oversized input. Unsupported formatting, blocks,
/// line breaks and excessive runs preserve the entire source as a literal.
pub fn reply_runs(source: &str) -> Option<Vec<ReplyRun>> {
    if source.len() > 2048 {
        return None;
    }
    let literal = || {
        Some(vec![ReplyRun {
            text: source.to_owned(),
            strong: false,
            code: false,
        }])
    };
    if source.contains(['\r', '\n']) {
        return literal();
    }
    let atoms = Atoms::default();
    let analysis = analyze_with(source, None, &atoms);
    if !matches!(analysis.blocks.as_slice(), [block] if block.kind == BlockKind::Body && block.quote == 0)
        || !analysis.replaced.is_empty()
        || !analysis.footnotes.is_empty()
        || analysis
            .constructs
            .iter()
            .any(|c| c.kind & !(BOLD | CODE) != 0)
        || analysis
            .spans
            .iter()
            .any(|(_, flags, href)| flags & !(BOLD | CODE) != 0 || !href.is_empty())
    {
        return literal();
    }
    let pieces = flatten(source, &atoms, &analysis);
    if !(1..=32).contains(&pieces.len()) {
        return literal();
    }
    Some(
        pieces
            .into_iter()
            .map(|p| ReplyRun {
                text: p.text,
                strong: p.weight == 700,
                code: p.mono,
            })
            .collect(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn same_vectors_as_the_browser() {
        for line in include_str!("../tests/replies.tsv").lines() {
            let mut fields = line.split('\t');
            let source = fields.next().unwrap();
            let runs = reply_runs(source).unwrap();
            let expected: Vec<_> = fields
                .map(|field| {
                    let (style, text) = field.split_once(':').unwrap();
                    ReplyRun {
                        text: text.into(),
                        strong: style == "strong",
                        code: style == "code",
                    }
                })
                .collect();
            assert_eq!(runs, expected, "{source}");
        }
    }

    #[test]
    fn preserve_unsupported_sources_and_bound_work() {
        for source in [
            "",
            "   ",
            "# Title",
            "> **quoted**",
            "- [ ] list",
            "**ok**\nnext",
            "a\rb",
            "*light*",
            "~~old~~",
            "[site](https://example.org)",
            "![alt](photo)",
            "https://example.org",
            "[^note]",
            "[^note]: definition",
            &"**a** . ".repeat(17),
        ] {
            let runs = reply_runs(source).unwrap();
            assert_eq!(
                runs,
                [ReplyRun {
                    text: source.into(),
                    strong: false,
                    code: false
                }]
            );
        }
        assert_eq!(reply_runs(&"**a** . ".repeat(16)).unwrap().len(), 32);
        assert!(reply_runs(&"🐚".repeat(512)).is_some());
        assert!(reply_runs(&"🐚".repeat(513)).is_none());
    }
}

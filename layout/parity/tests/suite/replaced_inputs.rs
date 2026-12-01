//! The renderer projects each generated input once for layout and for its browser page.
use super::Case;

#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub(super) enum Encoding {
    #[default]
    Web,
    Kernel,
}

/// The fixture supplies product declarations except on source turns for
/// which a same-field measurement cannot authorize the migration.
#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub(super) struct Source {
    pub(super) original_turn: Option<usize>,
    retained: u64,
}

impl Source {
    pub(super) fn has_held_turns(self) -> bool {
        self.retained != 0
    }

    pub(super) fn at(self, turn: usize) -> Encoding {
        if turn < 64 && self.retained & (1u64 << turn) != 0 {
            Encoding::Kernel
        } else {
            Encoding::Web
        }
    }
}

pub(super) fn named(id: &str) -> Source {
    let source = include_str!("../../replaced-inputs.tsv");
    let row = source
        .lines()
        .filter_map(|s| s.split_once('\t'))
        .find(|(key, _)| *key == id);
    let Some((_, values)) = row else {
        return Source::default();
    };
    let mut fields = values.split('\t');
    let original_turn = fields
        .next()
        .filter(|s| *s != "-")
        .map(|s| s.parse().unwrap());
    assert!(matches!(fields.next(), Some("replaced" | "columns" | "-")));
    let retained = fields
        .next()
        .unwrap()
        .split(',')
        .filter(|t| *t != "-")
        .fold(0, |mask, t| mask | (1u64 << t.parse::<u32>().unwrap()));
    assert!(fields.next().is_none());
    Source {
        original_turn,
        retained,
    }
}

pub(super) fn world(family: &str, seed: u64, baseline: bool) -> Source {
    let mode = if baseline { "baseline" } else { "geometry" };
    named(&format!(
        "layout_equality/size_cache.rs/{family}/{seed:08x}/{mode}"
    ))
}

impl Encoding {
    pub(super) fn apply(self, mut case: Case) -> Case {
        case.input_encoding = self;
        if self == Self::Web && case.kernel_publication {
            for node in &mut case.nodes {
                if node.css.contains("line-clamp:") {
                    let mut declarations = Vec::new();
                    for entry in node.css.split(';') {
                        if let Some(value) = entry.strip_prefix("line-clamp:") {
                            let web = super::departures::web_limit(&node.css, value);
                            if !web.is_empty() {
                                declarations.push(web.trim_end_matches(';').to_owned());
                            }
                        } else {
                            declarations.push(entry.to_owned());
                        }
                    }
                    node.css = declarations.join(";");
                }
            }
            case.recording_clamp = false;
        }
        case
    }
}

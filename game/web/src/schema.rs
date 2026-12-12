//! Native-only generator for a web page's `examples/schema.rs` output.
mod page;
use exact_game_core::{data::Shape, Data, Game, Publication};
use page::{render_page, shape, shape_with_caps};
use std::collections::BTreeSet;

/// Renders the JavaScript schema module expected by `game/web/build.mjs`:
/// `developmentCommands`, `input`, `argumentsShape`, `tickRate`, `seed`, and `names`.
pub fn render<G: Game>(seed: u64) -> Result<String, String> {
    render_page::<G>(seed, G::Args::shape(), false)
}

/// Prints the page schema module to stdout, panicking on any id collision.
pub fn print<G: Game>(seed: u64) {
    println!(
        "{}",
        render::<G>(seed).unwrap_or_else(|refused| panic!("{refused}"))
    );
}

type Rows = Vec<(&'static str, Shape)>;

/// A page using `export_bridge!`. Each table has its own namespace.
#[derive(Default)]
#[must_use]
pub struct Bridge<'a> {
    actions: &'a [&'a str],
    publications: Rows,
    messages_in: Rows,
    messages_out: Rows,
}

impl<'a> Bridge<'a> {
    /// Actions the page can press and release. Pass `&[]` for none.
    pub fn new(actions: &'a [&'a str]) -> Self {
        Self {
            actions,
            ..Self::default()
        }
    }

    /// A value the game presents with `Publish::new`.
    pub fn publication<T: Data>(mut self, value: Publication<T>) -> Self {
        self.publications.push(value.shape());
        self
    }

    /// A message sent by the page to the game.
    pub fn message_in<T: Data>(mut self, topic: Publication<T>) -> Self {
        self.messages_in.push(topic.shape());
        self
    }

    /// An event the page receives through `export_messages!`.
    pub fn message_out<T: Data>(mut self, topic: Publication<T>) -> Self {
        self.messages_out.push(topic.shape());
        self
    }

    /// Render the complete module. The build splits off the final `names` export.
    pub fn render<G: Game>(&self, seed: u64) -> Result<String, String> {
        check("actions", self.actions.iter().copied())?;
        let mut module = String::new();
        for (table, rows) in [
            ("publications", &self.publications),
            ("messagesIn", &self.messages_in),
            ("messagesOut", &self.messages_out),
        ] {
            check(table, rows.iter().map(|row| row.0))?;
            let entries = rows
                .iter()
                .map(|(name, s)| format!("{name:?}:{}", shape_with_caps(s, Some((256, 4096)))))
                .collect::<Vec<_>>()
                .join(",");
            module.push_str(&format!("export const {table} = {{{entries}}};\n"));
        }
        Ok(format!(
            "{module}export const bridgeWire = {};\n\
             export const actions = {:?};\n{}",
            shape(&Vec::<crate::HostRecord>::shape()),
            self.actions,
            render::<G>(seed)?,
        ))
    }

    /// Print only after all declarations and sidecar ids have passed validation.
    pub fn print<G: Game>(&self, seed: u64) {
        println!(
            "{}",
            self.render::<G>(seed)
                .unwrap_or_else(|refused| panic!("{refused}"))
        );
    }
}

fn check<'a>(table: &str, names: impl Iterator<Item = &'a str>) -> Result<(), String> {
    let mut seen = BTreeSet::new();
    for name in names {
        if name.trim().is_empty() || name.chars().any(char::is_control) || name == "__proto__" {
            return Err(format!("{table}: invalid {name:?}; fix: use a nonempty, printable name other than __proto__"));
        }
        if table == "messagesIn" && exact_game_core::development::topic_reserved(name) {
            return Err(format!(
                "{table}: reserved {name:?}; fix: use a game topic outside the development prefix"
            ));
        }
        if !seen.insert(name) {
            return Err(format!(
                "{table}: duplicate {name:?}; fix: declare the name once in this table"
            ));
        }
    }
    Ok(())
}

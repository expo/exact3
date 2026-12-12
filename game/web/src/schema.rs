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
            let mut entries = Vec::with_capacity(rows.len());
            for (name, payload) in rows {
                check_payload(payload).map_err(|fix| format!("{table}: {name:?}; fix: {fix}"))?;
                let value = shape_with_caps(payload, Some((256, 4096)));
                entries.push(format!("{name:?}:{value}"));
            }
            let entries = entries.join(",");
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
        if matches!(table, "publications" | "messagesOut") {
            // The host decodes names with TextDecoder, which consumes a leading BOM.
            if name.starts_with('\u{feff}') {
                return Err(format!(
                    "{table}: {name:?}; fix: remove the leading byte order mark"
                ));
            }
            // Leave room for the encoded <packet> refusal, even for an oversized value.
            const MAX_NAME_BYTES: usize = 65_506;
            if name.len() > MAX_NAME_BYTES {
                return Err(format!(
                    "{table}: name is {} bytes; fix: shorten it to {MAX_NAME_BYTES} UTF-8 bytes",
                    name.len()
                ));
            }
        }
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

fn check_payload(shape: &Shape) -> Result<(), &'static str> {
    match shape {
        Shape::Option(item) if matches!(**item, Shape::Option(_)) => {
            Err("use an enum for nested options because both absent cases decode as null")
        }
        Shape::Array(item, _) | Shape::Seq(item, _) | Shape::Option(item) => check_payload(item),
        Shape::Record(r) => r.fields.iter().try_for_each(|f| check_payload(&f.shape)),
        Shape::Enum(e) => e.variants.iter().flat_map(|v| &v.fields).try_for_each(|f| {
            if f.name == "name" {
                return Err(
                    "rename the variant field `name` because it holds the variant discriminator",
                );
            }
            check_payload(&f.shape)
        }),
        _ => Ok(()),
    }
}

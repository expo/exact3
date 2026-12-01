//! Native-only generator for a web page's `examples/schema.rs` output.
use exact_game_core::{data::Shape, Data, Game, InputEvent, Registration, Sim};
use std::collections::BTreeMap;

fn fields(fields: &[exact_game_core::data::Field]) -> String {
    fields
        .iter()
        .map(|f| format!("[{:?},{}]", f.name, shape(&f.shape)))
        .collect::<Vec<_>>()
        .join(",")
}

fn shape(s: &Shape) -> String {
    use Shape::*;
    match s {
        Record(r) => format!("{{record:[{}]}}", fields(&r.fields)),
        Enum(e) => format!(
            "{{variants:[{}]}}",
            e.variants
                .iter()
                .map(|v| format!("[{}, {:?}, [{}]]", v.tag, v.name, fields(&v.fields)))
                .collect::<Vec<_>>()
                .join(",")
        ),
        Array(item, n) => format!("{{array:[{n},{}]}}", shape(item)),
        Option(item) => format!("{{option:{}}}", shape(item)),
        Seq(item, _) => format!("{{seq:{}}}", shape(item)),
        _ => format!("'{s:?}'"),
    }
}

include!("../fixture/examples/schema/names.rs");

/// Renders the JavaScript schema module expected by `game/web/build.mjs`:
/// `developmentCommands`, `input`, `argumentsShape`, `tickRate`, `seed`, and `names`.
pub fn render<G: Game>(seed: u64) -> Result<String, String> {
    let description = exact_game_core::authoring::describe::<G, ()>()
        .map_err(|e| format!("authoring description refused: {e:?}"))?;
    let mut commands = vec![exact_game_core::development::PREFIX.to_string()];
    for tool in &description.tools {
        if tool.role == exact_game_core::authoring::Role::Commands {
            if let exact_game_core::authoring::Node::Enum(_, _, variants) =
                &description.nodes[tool.node as usize]
            {
                commands.extend(variants.iter().map(|v| v.name.clone()));
            }
        }
    }
    let names = collect_names(
        &G::registration(),
        [
            ("arguments", &G::Args::shape()),
            ("input", &InputEvent::shape()),
        ],
    )?;
    let rows: Vec<_> = names
        .iter()
        .map(|(id, (name, _))| format!("{id:?}:{name:?}"))
        .collect();
    Ok(format!(
        "export const developmentCommands = {commands:?};\n\
         export const input = {};\n\
         export const argumentsShape = {};\n\
         export const tickRate = {};\n\
         export const seed = {seed}n;\n\
         export const names = {{{}}};",
        shape(&InputEvent::shape()),
        shape(&G::Args::shape()),
        Sim::describe::<G>().tick_rate,
        rows.join(","),
    ))
}

/// Prints the page schema module to stdout, panicking on any id collision.
pub fn print<G: Game>(seed: u64) {
    println!(
        "{}",
        render::<G>(seed).unwrap_or_else(|refused| panic!("{refused}"))
    );
}

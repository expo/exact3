// The schema of a fixture's arguments, input and names: included by each fixture's
// `schema` example after it names its `Args` and `Drift`.
use exact_game_core::{data::Shape, Data, Game, InputEvent, Registration, Sim};
use std::collections::BTreeMap;

fn fields(fields: &[exact_game_core::data::Field], caps: Option<(u32, u32)>) -> String {
    fields
        .iter()
        .map(|f| format!("[{:?},{}]", f.name, shape_with_caps(&f.shape, caps)))
        .collect::<Vec<_>>()
        .join(",")
}
fn shape(s: &Shape) -> String {
    shape_with_caps(s, None)
}
fn shape_with_caps(s: &Shape, caps: Option<(u32, u32)>) -> String {
    use Shape::*;
    match s {
        Record(r) => format!("{{record:[{}]}}", fields(&r.fields, caps)),
        Enum(e) => format!(
            "{{variants:[{}]}}",
            e.variants
                .iter()
                .map(|v| format!("[{}, {:?}, [{}]]", v.tag, v.name, fields(&v.fields, caps)))
                .collect::<Vec<_>>()
                .join(",")
        ),
        Array(item, n) => format!("{{array:[{n},{}]}}", shape_with_caps(item, caps)),
        Option(item) => format!("{{option:{}}}", shape_with_caps(item, caps)),
        Seq(item, cap) if caps.is_some() => format!(
            "{{seq:{},max:{}}}",
            shape_with_caps(item, caps),
            if cap.0 == u32::MAX {
                caps.unwrap().0
            } else {
                cap.0
            }
        ),
        Seq(item, _) => format!("{{seq:{}}}", shape_with_caps(item, caps)),
        Str(cap) if caps.is_some() => format!(
            "{{str:{}}}",
            if cap.0 == u32::MAX {
                caps.unwrap().1
            } else {
                cap.0
            }
        ),
        Bool | U8 | U16 | U32 | U64 | I8 | I16 | I32 | I64 | F32 | F64 | Str(_) => {
            format!("'{s:?}'")
        }
    }
}

include!("names.rs");

fn sidecar(registration: &Registration, more: &[Shape]) -> Result<Names, String> {
    collect_names(
        registration,
        more.iter()
            .enumerate()
            .map(|(i, s)| (if i == 0 { "arguments" } else { "input" }, s)),
    )
}

/// The words a delivery's files are scanned for: the reserved topic prefix, then
/// each development command's name.
fn development_commands() -> Vec<String> {
    let description = exact_game_core::authoring::describe::<Drift, ()>().unwrap();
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
    commands
}

fn main() {
    println!(
        "export const developmentCommands = {:?};",
        development_commands()
    );
    println!("export const input = {};", shape(&InputEvent::shape()));
    println!("export const argumentsShape = {};", shape(&Args::shape()));
    println!(
        "export const tickRate = {};",
        Sim::describe::<Drift>().tick_rate
    );
    println!("export const seed = {}n;", exact_game_drift::SEED);
    let more = [Args::shape(), InputEvent::shape()];
    let names =
        sidecar(&Drift::registration(), &more).unwrap_or_else(|refused| panic!("{refused}"));
    // A single map has an unambiguous bare name in the page wire format.
    let several_maps = names
        .iter()
        .filter(|(k, (n, _))| *n == MAP && k.contains('/'))
        .count()
        > 1;
    let rows: Vec<_> = names
        .iter()
        .filter(|(id, (name, shape))| {
            several_maps
                || !id.contains('/')
                || !matches!((name, shape), (&MAP | &ENTRY, Some(Shape::Record(_))))
        })
        .map(|(id, (name, _))| format!("{id:?}:{name:?}"))
        .collect();
    println!("export const names = {{{}}};", rows.join(","));
}

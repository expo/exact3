//! The page schema printer, which the library builds natively only.
#![cfg(not(target_arch = "wasm32"))]
use exact_game_core::data::{fnv1a, Field, Record, Seq, Shape, Str};
use exact_game_core::{
    components, Data, Game, Input, PagedDifference, PagedMap, PagedResource, Publication,
    Registration, World,
};
use exact_game_web::schema::{self, Bridge};

#[derive(Clone, Default, PartialEq, Data)]
struct MapA(PagedMap<u32, u32>);
impl PagedResource for MapA {
    fn paged_hash(&self, cached: bool) -> u64 {
        self.0.digest(cached)
    }
    fn paged_difference(&self, other: &Self) -> Option<PagedDifference> {
        self.0.first_difference(&other.0, vec![0])
    }
}

#[derive(Clone, Default, PartialEq, Data)]
struct MapB(PagedMap<u64, u8>);
impl PagedResource for MapB {
    fn paged_hash(&self, cached: bool) -> u64 {
        self.0.digest(cached)
    }
    fn paged_difference(&self, other: &Self) -> Option<PagedDifference> {
        self.0.first_difference(&other.0, vec![0])
    }
}

components! { resources: [MapA, MapB] }

struct MultiMapGame;
impl Game for MultiMapGame {
    type Args = ();
    fn registration() -> Registration {
        Registration::new()
            .hz(60)
            .list(list())
            .paged::<MapA>()
            .paged::<MapB>()
    }
    fn setup(_: &mut World, _: &()) {}
    fn tick(_: &mut World, _: &Input, _: &()) {}
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Data)]
#[data(name = "schema.seeded_clash")]
struct ClashA {
    a: u32,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Data)]
#[data(name = "schema.seeded_clash")]
struct ClashB {
    a: u32,
    b: u32,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Data)]
struct ClashArgs {
    first: ClashA,
    second: ClashB,
}

struct SeededClashGame;
impl Game for SeededClashGame {
    type Args = ClashArgs;
    fn registration() -> Registration {
        Registration::new().hz(60)
    }
    fn setup(_: &mut World, _: &ClashArgs) {}
    fn tick(_: &mut World, _: &Input, _: &ClashArgs) {}
}

/// A record named as the paged map's entry, under its id, with other fields:
/// an unrelated type, not one of the maps' entries.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct UnrelatedEntry(u8);
impl Data for UnrelatedEntry {
    fn encode(&self, w: &mut exact_game_core::data::Writer) {
        self.0.encode(w);
    }
    fn decode(
        r: &mut exact_game_core::data::Reader,
    ) -> Result<Self, exact_game_core::data::DecodeError> {
        u8::decode(r).map(Self)
    }
    fn shape() -> Shape {
        Shape::Record(Record {
            id: fnv1a(b"exact.paged.entry"),
            name: "Entry",
            fields: vec![Field {
                tag: 0,
                name: "unrelated",
                shape: Shape::U8,
                default: None,
            }],
            retired: exact_game_core::data::Retired::default(),
        })
    }
}

struct EntryClashGame;
impl Game for EntryClashGame {
    type Args = UnrelatedEntry;
    fn registration() -> Registration {
        MultiMapGame::registration()
    }
    fn setup(_: &mut World, _: &UnrelatedEntry) {}
    fn tick(_: &mut World, _: &Input, _: &UnrelatedEntry) {}
}

/// Each paged map is named under the resource that owns it, and its entry
/// under that map; a record outside any map that takes the entry's name and id
/// is refused as any collision is.
#[test]
fn each_paged_map_is_named_by_its_owner_and_an_unrelated_entry_is_refused() {
    let out = schema::render::<MultiMapGame>(7).unwrap();
    let map = format!("/{:#018x}\":\"PagedMap\"", fnv1a(b"exact.paged.map"));
    let entry = format!("/{:#018x}\":\"Entry\"", fnv1a(b"exact.paged.entry"));
    assert_eq!(
        out.matches(&map).count(),
        2,
        "one map row per owner:\n{out}"
    );
    assert_eq!(
        out.matches(&entry).count(),
        2,
        "one entry row per map:\n{out}"
    );
    let refused = schema::render::<EntryClashGame>(7).unwrap_err();
    assert!(
        refused.contains("two types named `Entry` have one id"),
        "{refused}"
    );
}

#[test]
fn render_accepts_multiple_paged_maps_and_rejects_seeded_collision() {
    let out = schema::render::<MultiMapGame>(7).expect("multiple PagedMap must succeed");
    let expected_cmd = format!(
        "export const developmentCommands = [{:?}];",
        exact_game_core::development::PREFIX
    );
    assert!(out.contains(&expected_cmd), "got:\n{out}");
    assert!(out.contains("export const tickRate = 60;"));
    assert!(out.contains("export const seed = 7n;"));
    assert!(out.contains("\"PagedMap\""));
    assert!(out.contains("\"Entry\""));

    // Seeded defect: two distinct non-container records sharing one wire name/id must fail.
    let err = schema::render::<SeededClashGame>(7)
        .expect_err("colliding wire names with different shapes must be refused");
    assert!(
        err.contains("schema.seeded_clash"),
        "expected colliding type name in error, got: {err}"
    );
}

const HUD: Publication<[u32; 8]> = Publication::named("route");

#[test]
fn a_bridge_adds_the_host_imports_before_the_page_sidecar() {
    let page = schema::render::<MultiMapGame>(7).unwrap();
    let exports: Vec<_> = page
        .lines()
        .map(|line| line.split_whitespace().nth(2).unwrap())
        .collect();
    assert_eq!(
        exports,
        [
            "developmentCommands",
            "input",
            "argumentsShape",
            "tickRate",
            "seed",
            "names"
        ]
    );
    let module = Bridge::new(&["go", "turn"])
        .publication(HUD)
        .render::<MultiMapGame>(7)
        .unwrap();
    let bridge = module.strip_suffix(&page).expect("unchanged base schema");
    assert_eq!(
        bridge,
        "export const publications = {\"route\":{array:[8,'U32']}};\n\
         export const messagesIn = {};\n\
         export const messagesOut = {};\n\
         export const bridgeWire = {seq:{record:[[\"kind\",'U8'],[\"name\",'Str'],[\"payload\",{seq:'U8'}]]}};\n\
         export const actions = [\"go\", \"turn\"];\n"
    );
}

#[derive(Clone, Copy, Data)]
enum Choice {
    #[data(tag = 3)]
    Pick { labels: Option<Seq<Str<12>, 4>> },
}

#[test]
fn bridge_payloads_keep_nested_caps_in_each_direction() {
    let choice = Publication::<Choice>::named("choice");
    let log = Publication::<Vec<String>>::named("log");
    let module = Bridge::new(&[])
        .publication(HUD)
        .publication(log)
        .message_in(choice)
        .message_out(log)
        .render::<MultiMapGame>(7)
        .unwrap();
    let log = r#""log":{seq:{str:4096},max:256}"#;
    assert!(module.contains(&format!(
        "publications = {{\"route\":{{array:[8,'U32']}},{log}}};"
    )));
    assert!(module.contains(
        r#"messagesIn = {"choice":{variants:[[3, "Pick", [["labels",{option:{seq:{str:12},max:4}}]]]]}};"#
    ), "{module}");
    assert!(module.contains(&format!("messagesOut = {{{log}}};")));
    assert!(module.contains("export const actions = [];"));
}

#[test]
fn seeded_ambiguous_bridge_declarations_fail_before_output() {
    let other = Publication::<u8>::named("route");
    for (table, bridge) in [
        (
            "publications",
            Bridge::new(&[]).publication(HUD).publication(other),
        ),
        (
            "messagesIn",
            Bridge::new(&[]).message_in(HUD).message_in(HUD),
        ),
        (
            "messagesOut",
            Bridge::new(&[]).message_out(HUD).message_out(other),
        ),
        ("actions", Bridge::new(&["go", "go"])),
        ("actions", Bridge::new(&[""])),
        ("actions", Bridge::new(&["go\0x"])),
        (
            "publications",
            Bridge::new(&[]).publication(Publication::<u8>::named("__proto__")),
        ),
        (
            "messagesIn",
            Bridge::new(&[]).message_in(Publication::<u8>::named("exact.dev/test")),
        ),
    ] {
        let refused = bridge.render::<MultiMapGame>(7).unwrap_err();
        assert!(
            refused.contains(table) && refused.contains("fix:"),
            "{refused}"
        );
    }
    let refused = Bridge::new(&[])
        .publication(HUD)
        .render::<SeededClashGame>(7)
        .unwrap_err();
    assert!(refused.contains("schema.seeded_clash"), "{refused}");
}

#[derive(Clone, Copy, Data)]
enum Edit {
    Rename { name: Str<12> },
}

#[derive(Clone, Copy, Data)]
struct Edits {
    history: [Option<Edit>; 2],
}

#[test]
fn seeded_payloads_that_lose_information_in_javascript_are_refused() {
    let edits = Publication::<Vec<Edits>>::named("edits");
    let nested = Publication::<[Option<Option<u8>>; 2]>::named("values");
    for (field, bridge) in [
        ("edits", Bridge::new(&[]).publication(edits)),
        ("edits", Bridge::new(&[]).message_out(edits)),
        ("values", Bridge::new(&[]).message_in(nested)),
    ] {
        let err = bridge.render::<MultiMapGame>(7).unwrap_err();
        assert!(err.contains(field) && err.contains("fix:"), "{err}");
    }
}

#[test]
fn seeded_byte_order_mark_cannot_alias_another_host_name() {
    let renamed = Publication::<u8>::named("\u{feff}route");
    for bridge in [
        Bridge::new(&[]).publication(HUD).publication(renamed),
        Bridge::new(&[]).message_out(renamed),
    ] {
        let err = bridge.render::<MultiMapGame>(7).unwrap_err();
        assert!(err.contains("fix:"), "{err}");
    }
}

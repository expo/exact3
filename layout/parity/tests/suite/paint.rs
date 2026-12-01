use super::{corpus, engine, Outcome};

const INPUT: &str = include_str!("../../../../kernel/tests/it/fixtures/browser_paint_order.tsv");
const CONTROLS: &str = include_str!("../../paint-controls.tsv");

#[test]
#[ignore = "requires the pinned browser"]
fn browser_paint_order() {
    let out = std::process::Command::new("bun")
        .arg(std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("paint.mjs"))
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert_eq!(String::from_utf8(out.stdout).unwrap(), CONTROLS);
    let family = std::process::Command::new("bun")
        .arg(std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("paint.mjs"))
        .arg("--family")
        .output()
        .unwrap();
    assert!(
        family.status.success(),
        "{}",
        String::from_utf8_lossy(&family.stderr)
    );
    assert_eq!(String::from_utf8(family.stdout).unwrap(), FAMILY);
}

const FAMILY: &str = include_str!("../../paint-family.tsv");

#[test]
fn generated_hit_stacks() {
    let mut failures = Vec::new();
    let mut tested = 0;
    for row in FAMILY.lines() {
        let case = corpus::fixture("paint-family.tsv", row, corpus::Variant::Original);
        let hits = engine::evaluate(&case, 0.);
        tested += case.paint.as_ref().unwrap().0.len();
        if hits != Outcome::Matched {
            failures.push((row.split('\t').next().unwrap(), hits));
        }
    }
    assert_eq!(tested, 3520);
    assert!(failures.is_empty(), "{failures:?}");
}

#[test]
fn sampled_fragment_order() {
    let mut failures = Vec::new();
    let mut seed_differences = 0;
    for row in INPUT.lines() {
        let mut case = corpus::fixture("browser_paint_order.tsv", row, corpus::Variant::Original);
        let result = engine::evaluate(&case, 0.);
        for node in &mut case.nodes {
            node.css = node
                .css
                .split(';')
                .filter(|v| !v.starts_with("z-index:"))
                .collect::<Vec<_>>()
                .join(";");
        }
        seed_differences += usize::from(matches!(engine::evaluate(&case, 0.), Outcome::Differs(_)));
        if !matches!(result, Outcome::Matched) {
            failures.push((row.split('\t').next().unwrap(), result));
        }
    }
    assert!(seed_differences > 0);
    eprintln!("Removing stacking levels changed {seed_differences} of 23 captures");
    assert!(failures.is_empty(), "{failures:#?}");
}

#[test]
fn hit_stacks_distinguish_each_phase() {
    for (name, node, before, after) in [
        ("phase/flex/true", 2, "display:flex", "display:block"),
        ("order/grid/2/1/true", 4, "order:1", "order:-1"),
        ("context/flex/relative/auto", 4, "z-index:auto", "z-index:0"),
        (
            "context/grid/sticky/auto",
            4,
            "position:sticky",
            "position:relative",
        ),
    ] {
        let row = FAMILY
            .lines()
            .find(|l| l.split_once('\t').unwrap().0 == name)
            .unwrap();
        let mut case = corpus::fixture("paint-family.tsv", row, corpus::Variant::Original);
        assert_eq!(engine::evaluate(&case, 0.), Outcome::Matched);
        let css = &mut case.nodes.iter_mut().find(|n| n.id == node).unwrap().css;
        let declarations: Vec<_> = css.split(';').collect();
        assert_eq!(declarations.iter().filter(|v| **v == before).count(), 1);
        *css = declarations
            .into_iter()
            .map(|v| if v == before { after } else { v })
            .collect::<Vec<_>>()
            .join(";");
        assert!(
            matches!(engine::evaluate(&case, 0.), Outcome::Differs(why) if why.starts_with("paint at")),
            "{name}"
        );
    }
}

pub struct Capture(Vec<([f64; 2], Vec<u32>)>);

impl Capture {
    pub fn read(name: &str, probes: &str) -> Self {
        let fields = CONTROLS
            .lines()
            .find_map(|line| {
                let mut fields = line.split('\t');
                (fields.next() == Some(name)).then_some(fields)
            })
            .expect("missing paint capture");
        Self::from_fields(probes, fields)
    }

    pub fn from_fields<'a>(probes: &str, mut fields: impl Iterator<Item = &'a str>) -> Self {
        let points = probes
            .split_whitespace()
            .map(|pair| {
                let (x, y) = pair.split_once(',').unwrap();
                let stack = fields
                    .next()
                    .unwrap()
                    .split(',')
                    .map(|id| id.parse().unwrap())
                    .collect();
                ([x.parse().unwrap(), y.parse().unwrap()], stack)
            })
            .collect();
        assert!(fields.next().is_none());
        Self(points)
    }

    pub fn compare(
        &self,
        boxes: &[(u32, exact_layout::LayoutRect)],
        fields: &mut super::agreements::Fields,
    ) -> Outcome {
        let mut difference = None;
        for (index, &([x, y], ref want)) in self.0.iter().enumerate() {
            let actual: Vec<_> = boxes
                .iter()
                .rev()
                .filter_map(|(id, r)| {
                    let hit = x >= r.x.to_f64()
                        && x < (r.x + r.width).to_f64()
                        && y >= r.y.to_f64()
                        && y < (r.y + r.height).to_f64();
                    hit.then_some(*id)
                })
                .collect();
            if actual == *want {
                fields.keep(0, index, super::agreements::Field::HitStack);
            } else {
                difference.get_or_insert_with(|| {
                    Outcome::Differs(format!(
                        "paint at {x},{y}: expected {want:?} got {actual:?}"
                    ))
                });
            }
        }
        difference.unwrap_or(Outcome::Matched)
    }
}

fn style(css: &str) -> Result<exact_layout::PaintStyle, exact_layout::LayoutRefusal> {
    let unsupported = || exact_layout::LayoutRefusal::UnlinkedSolver("paint-value");
    let mut style = exact_layout::PaintStyle::default();
    for (key, value) in css.split(';').filter_map(|d| d.split_once(':')) {
        match key {
            "z-index" if value != "auto" => {
                style.z_index = Some(value.parse().map_err(|_| unsupported())?)
            }
            "opacity" => {
                style.isolates |= value
                    .parse::<f32>()
                    .ok()
                    .filter(|v| v.is_finite())
                    .ok_or_else(unsupported)?
                    < 1.
            }
            "isolation" => match value {
                "isolate" => style.isolates = true,
                "auto" => (),
                _ => return Err(unsupported()),
            },
            "scale" | "transform" | "filter" | "rotate" | "translate" | "backdrop-filter" => {
                style.isolates |= value != "none"
            }
            _ => (),
        }
    }
    Ok(style)
}

/// A document and each active top-layer subtree have their own accepted
/// root. Snapshot each while accepted and assemble them only after all layouts succeed.
pub struct Layers {
    styles: std::collections::HashMap<exact_layout::NodeKey, (u32, exact_layout::PaintStyle)>,
    roots: std::collections::BTreeMap<Option<usize>, Vec<(u32, exact_layout::LayoutRect)>>,
}

impl Layers {
    pub fn new(
        case: &super::Case,
        keys: &std::collections::HashMap<u32, exact_layout::NodeKey>,
        surfaces: impl Iterator<Item = u32>,
    ) -> Result<Self, exact_layout::LayoutRefusal> {
        let mut ranks = std::collections::BTreeSet::new();
        for id in surfaces {
            let rank = case.hosts.top_layer.get(&id).ok_or(
                exact_layout::LayoutRefusal::UnlinkedSolver("paint-host-embedding"),
            )?;
            if !ranks.insert(rank) {
                return Err(exact_layout::LayoutRefusal::UnlinkedSolver(
                    "top-layer-activation-order",
                ));
            }
        }
        Ok(Self {
            styles: case
                .nodes
                .iter()
                .map(|n| Ok((keys[&n.id], (n.id, style(&n.css)?))))
                .collect::<Result<_, exact_layout::LayoutRefusal>>()?,
            roots: Default::default(),
        })
    }

    pub fn snapshot(
        &mut self,
        job: &exact_layout::LayoutJob,
        rank: Option<usize>,
    ) -> Result<(), exact_layout::LayoutRefusal> {
        let virtual_root = exact_layout::PaintStyle {
            isolates: true,
            z_index: None,
        };
        let paint = job.paint_order(|key| self.styles.get(&key).map_or(virtual_root, |v| v.1))?;
        let boxes = paint
            .into_iter()
            .filter_map(|f| Some((self.styles.get(&f.node)?.0, f.visible_bounds)))
            .collect();
        self.roots.insert(rank, boxes);
        Ok(())
    }

    pub fn finish(self) -> Vec<(u32, exact_layout::LayoutRect)> {
        self.roots.into_values().flatten().collect()
    }
}

#[test]
fn top_layer_paint_follows_activation() {
    for row in include_str!("../../top-layer-controls.tsv")
        .lines()
        .filter_map(|r| r.strip_prefix("stack/"))
    {
        let (order, stack) = row.split_once('\t').unwrap();
        let ids = |s: &str| {
            s.split(',')
                .map(|v| v.parse::<u32>().unwrap())
                .collect::<Vec<_>>()
        };
        let mut nodes = vec![
            serde_json::json!([1, null, "View", "width:320px;height:480px", ""]),
            serde_json::json!([
                2,
                1,
                "View",
                "position:absolute;left:0;top:0;width:320px;height:480px;z-index:1000",
                ""
            ]),
        ];
        for id in [3, 4] {
            nodes.push(serde_json::json!([id,1,"View","position:fixed;left:0;top:0;width:40px;height:40px","",{"props":["popover=Str(\"manual\")"],"host_block":"HostBlock { tactic: BlockTactic([0, 1, 2, 3]), width: Fit(320.0), height: Fit(480.0) }"}]));
        }
        let mut case = corpus::rust_case(
            &serde_json::json!(["activation", nodes, [], "top-layer"]).to_string(),
        );
        assert_eq!(
            engine::evaluate(&case, 0.),
            Outcome::unsupported("top-layer-activation-order")
        );
        case.extra.clear();
        case.paint = Some(Capture(vec![([4., 4.], ids(stack))]));
        case.hosts.top_layer.clear();
        let starts = case.layout_starts.get();
        assert_eq!(
            engine::evaluate(&case, 0.),
            Outcome::unsupported("paint-host-embedding")
        );
        assert_eq!(case.layout_starts.get(), starts);
        for id in [3, 4] {
            case.hosts.top_layer.insert(id, 0);
        }
        assert_eq!(
            engine::evaluate(&case, 0.),
            Outcome::unsupported("top-layer-activation-order")
        );
        assert_eq!(case.layout_starts.get(), starts);
        let geometry = engine::solved(&case).expect("geometry is independent of paint order");
        assert_eq!(geometry.nodes[&3].0[..4], [0., 0., 40., 40.]);
        let order = ids(order);
        for (rank, id) in order.iter().enumerate() {
            case.hosts.top_layer.insert(*id, rank);
        }
        assert_eq!(engine::evaluate(&case, 0.), Outcome::Matched);
        for (rank, id) in order.iter().rev().enumerate() {
            case.hosts.top_layer.insert(*id, rank);
        }
        assert!(matches!(engine::evaluate(&case, 0.), Outcome::Differs(_)));
    }
}

#[test]
fn sampled_hits_follow_the_padding_edge_clip() {
    for overflow in ["hidden", "visible"] {
        let name = format!("clip/{overflow}");
        let row=format!("{name}\twidth:100px;height:100px\t2>1>position:relative;width:30px;height:30px;overflow:{overflow};border-width:2px;border-style:solid> & 3>2>position:absolute;left:20px;top:10px;width:50px;height:20px>\t25,18 33,18 60,18\t-");
        let mut case = corpus::fixture("browser_paint_order.tsv", &row, corpus::Variant::Original);
        assert_eq!(engine::evaluate(&case, 0.), Outcome::Matched);
        if overflow == "hidden" {
            case.nodes[1].css = case.nodes[1]
                .css
                .replace("overflow:hidden", "overflow:visible");
            assert!(matches!(engine::evaluate(&case, 0.), Outcome::Differs(_)));
        }
    }
}

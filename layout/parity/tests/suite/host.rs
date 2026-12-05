use super::{
    attribution::Browser,
    corpus::{fixture, Variant},
    engine, Outcome,
};

#[test]
#[ignore = "requires the pinned browser"]
fn browser_host_containing_blocks() {
    let mut browser = Browser::start().unwrap();
    for (position, inset) in [
        ("relative", "top:10px"),
        ("relative", "bottom:10%"),
        ("static", "top:10px"),
    ] {
        let css = format!("position:{position};{inset};width:24px;height:18px");
        let html = format!(
            r#"<div xmlns="http://www.w3.org/1999/xhtml" data-width="320" data-height="480" style="position:relative;width:80px;height:60px"><div id="n2" style="{css}"></div></div>"#
        );
        let observed = browser.measure(&[html]).unwrap();
        let [x, y, w, h] = observed[0][&2].frame.unwrap();
        let row = format!(
            "fit\twidth:320px;height:480px\t2>1>{css}>\t-\t1=0,0,320,480 2={x},{y},{w},{h}\t-"
        );
        let mut case = fixture("browser_host_block.tsv", &row, Variant::Original);
        case.hosts.blocks.insert(
            2,
            block([(HostAxis::Fit, 80.), (HostAxis::Definite, 60.)]).unwrap(),
        );
        assert_eq!(engine::evaluate(&case, 0.), Outcome::Matched, "{css}");
    }
    for (w, h) in [(64, 32), (129, 77), (231, 111)] {
        // The view following the detached subtree stays at the start of the page.
        let css = "position:absolute;inset:0";
        let html = format!(
            r#"<div xmlns="http://www.w3.org/1999/xhtml" data-width="320" data-height="480" style="position:relative;width:{w}px;height:{h}px"><div id="n2" style="{css}"><div id="n3" style="width:50%;height:25%"></div></div></div>"#
        );
        let page = browser.measure(&[html]).unwrap();
        let f = page[0][&3].frame.unwrap();
        let row = format!("host\twidth:320px;height:480px\t2>1>position:absolute;left:0;right:0;top:0;bottom:0> & 3>2>width:50%;height:25%> & 4>1>height:12px>\t2:{w}x{h}\t1=0,0,320,480 2=0,0,{w},{h} 3={},{},{},{} 4=0,0,320,12\t2={w},{h}",f[0],f[1],f[2],f[3]);
        let mut case = fixture("browser_host_block.tsv", &row, Variant::Original);
        assert_eq!(engine::evaluate(&case, 0.), Outcome::Matched);
        case.hosts.blocks.clear();
        case.hosts.used.clear();
        assert!(matches!(engine::evaluate(&case, 0.), Outcome::Differs(_)));
    }
}

use exact_layout::{HostAxis, HostBlock, LeafMetrics};
use std::collections::BTreeMap;

#[derive(Default)]
pub struct Hosts {
    pub blocks: BTreeMap<u32, HostBlock>,
    pub top_layer: BTreeMap<u32, usize>,
    pub used: BTreeMap<u32, [f64; 2]>,
}

fn block(axes: [(HostAxis, f32); 2]) -> Result<HostBlock, &'static str> {
    if axes.iter().any(|(_, v)| !v.is_finite() || *v < 0.) {
        return Err("host-block-size");
    }
    let source = LeafMetrics::fixed(axes.map(|(_, v)| super::style::unit(v)));
    HostBlock::measure(&source, axes.map(|(a, _)| a)).map_err(|_| "host-block-size")
}

impl Hosts {
    pub fn fixture(&mut self, blocks: &str, used: &str) {
        for value in blocks.split_whitespace() {
            let (id, size) = value.split_once(':').unwrap();
            let (w, h) = size.split_once('x').unwrap();
            let axes = [w, h].map(|s| match s.strip_prefix("<=") {
                Some(max) => (HostAxis::Maximum, max.parse().unwrap()),
                None => (HostAxis::Definite, s.parse().unwrap()),
            });
            self.blocks.insert(
                id.parse().unwrap(),
                block(axes).expect("valid fixture offer"),
            );
        }
        for value in used.split_whitespace() {
            let (id, size) = value.split_once('=').unwrap();
            let (w, h) = size.split_once(',').unwrap();
            self.used.insert(
                id.parse().unwrap(),
                [w.parse().unwrap(), h.parse().unwrap()],
            );
        }
    }

    pub fn native(&mut self, id: u32, data: &str) -> Result<(), &'static str> {
        let parts = data
            .strip_prefix("HostBlock { tactic: BlockTactic([0, 1, 2, 3]), width: ")
            .and_then(|v| v.strip_suffix(" }"))
            .and_then(|v| v.split_once(", height: "))
            .ok_or("host-block-tactic")?;
        let axis = |s: &str| {
            let (kind, num) = s
                .strip_suffix(')')
                .and_then(|v| v.split_once('('))
                .ok_or("host-block-axis")?;
            Ok((
                match kind {
                    "Fit" => HostAxis::Fit,
                    "Is" => HostAxis::Definite,
                    "AtMost" => HostAxis::Maximum,
                    _ => return Err("host-block-axis"),
                },
                num.parse().map_err(|_| "host-block-size")?,
            ))
        };
        self.blocks
            .insert(id, block([axis(parts.0)?, axis(parts.1)?])?);
        Ok(())
    }
}

#[test]
fn recorded_host_blocks() {
    let rows = include_str!("../fixtures/kernel_it/fixtures/browser_host_block.tsv");
    let mut failures = Vec::new();
    for row in rows.lines() {
        let case = fixture("browser_host_block.tsv", row, Variant::Original);
        let result = engine::evaluate(&case, 0.);
        if !matches!(result, Outcome::Matched | Outcome::Partial(_)) {
            failures.push((row.split('\t').next().unwrap(), result));
        }
    }
    assert!(failures.is_empty(), "{failures:#?}");
}

const TOP: &str = include_str!("../../top-layer-controls.tsv");

#[test]
#[ignore = "requires the pinned browser"]
fn browser_top_layer() {
    let out = std::process::Command::new("bun")
        .arg(std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("paint.mjs"))
        .arg("--top-layer")
        .output()
        .unwrap();
    assert!(out.status.success());
    assert_eq!(String::from_utf8(out.stdout).unwrap(), TOP);
}

#[test]
fn top_layer_escapes_the_clipped_ancestor() {
    for row in TOP
        .lines()
        .filter(|l| !l.split('\t').next().unwrap().contains('/'))
    {
        let v: Vec<f64> = row.split('\t').map(|v| v.parse().unwrap()).collect();
        let nodes = serde_json::json!([
            [1,null,"View","position:relative;width:320px;height:480px",""],
            [2,1,"View","position:relative;left:5px;top:9px;width:8px;height:8px;overflow:hidden",""],
            [3,2,"View",format!("position:fixed;left:{}px;top:20px;width:{}px;height:15px",v[1],v[0]),"",{"props":["popover=Str(\"manual\")"],"host_block":"HostBlock { tactic: BlockTactic([0, 1, 2, 3]), width: Fit(320.0), height: Fit(480.0) }"}]
        ]);
        let port = serde_json::json!(["viewport", nodes, [[3, &v[2..]]], "top-layer"]);
        let mut case = super::corpus::rust_case(&port.to_string());
        let result = engine::evaluate(&case, 0.);
        assert!(
            matches!(result,Outcome::Partial(ref s) if s.starts_with("4/")),
            "{result:?}"
        );
        case.hosts.top_layer.clear();
        assert!(matches!(engine::evaluate(&case, 0.), Outcome::Differs(_)));
    }
}

/// Viewport lengths keep the page's basis inside a detached host block.
pub fn viewport_lengths(
    css: &str,
    offer: [exact_layout::Available; 2],
) -> std::borrow::Cow<'_, str> {
    if !css.contains("vw") && !css.contains("vh") {
        return css.into();
    }
    let decls = css
        .split(';')
        .map(|d| {
            if let Some((name, v)) = d.split_once(':') {
                for (a, suffix) in ["vw", "vh"].into_iter().enumerate() {
                    if let (Some(n), exact_layout::Available::Definite(size)) = (
                        v.strip_suffix(suffix).and_then(|n| n.parse::<f64>().ok()),
                        offer[a],
                    ) {
                        return format!("{name}:{}px", n * size.to_f64() / 100.);
                    }
                }
            }
            d.to_owned()
        })
        .collect::<Vec<_>>();
    decls.join(";").into()
}

pub fn observed_top_layer(name: &str) -> Option<(u32, [Option<f64>; 6])> {
    TOP.lines().find_map(|line| {
        let mut f = line.split('\t');
        if f.next()? != name || !name.contains('/') {
            return None;
        }
        let id = f.next()?.parse().unwrap();
        Some((
            id,
            std::array::from_fn(|_| f.next().map(|n| n.parse().unwrap())),
        ))
    })
}

#[test]
fn an_invalid_host_axis_keeps_the_previous_offer() {
    let mut hosts = Hosts::default();
    let post = |s| {
        format!(
            "HostBlock {{ tactic: BlockTactic([0, 1, 2, 3]), width: Is(80), height: Fit({s}) }}"
        )
    };
    hosts.native(2, &post("20")).unwrap();
    let previous = hosts.blocks[&2].offer();
    for size in ["NaN", "-1", "invalid"] {
        assert_eq!(hosts.native(2, &post(size)), Err("host-block-size"));
        assert_eq!(hosts.blocks[&2].offer(), previous);
    }
}

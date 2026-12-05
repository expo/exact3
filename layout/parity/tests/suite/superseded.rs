//! A protected source observation can change only at the precision with which
//! the pinned browser read this box on this turn.
use super::{
    agreements::{self, Fields},
    attribution, corpus, departures, engine, floor, generated, ledger_path, Expected,
};
use std::collections::{BTreeMap, HashMap};
use std::fmt::Write as _;

const VERSION: &str = "156.0.8078.4";
const HEADER: &str =
    "# document\tturn\tpage\tbox\trecord\tfield\toriginal\tmeasured\tpublication\treading\tcontrol-page\tbrowser\n";

type ByTurn = BTreeMap<usize, Vec<Measurement>>;
#[derive(Default)]
pub(super) struct Ledger(BTreeMap<String, ByTurn>);

#[derive(Clone)]
pub(super) struct Measurement {
    page: u64,
    control: Option<u64>,
    box_id: u32,
    record: usize,
    field: agreements::Field,
    old: f64,
    measured: f64,
    reading: attribution::Reading,
}

pub(super) fn at_measurement(
    field: &str,
    measured: f64,
    reading: attribution::Reading,
    value: f64,
) -> bool {
    use super::scroll_size::{judge, units, Recorded, Scroll, Site};
    use attribution::Reading::*;
    if !matches!(
        field,
        "content-width" | "content-height" | "overflow x" | "overflow y"
    ) {
        return value.to_bits() == measured.to_bits();
    }
    let extent = if reading == MinimumOffset {
        value.trunc()
    } else {
        value
    };
    let Some(count) = units(extent) else {
        return false;
    };
    let recorded = match reading {
        WholePixel(_) | MinimumOffset if measured.fract() == 0. => {
            Recorded::Getter(measured as i64)
        }
        BorderMinimum(getter) => Recorded::Getter(i64::from(getter)),
        Exact => Recorded::Extent(measured),
        _ => return false,
    };
    judge(Site::SupersededField, recorded, count, None).scroll == Scroll::Agrees
        && match reading {
            BorderMinimum(_) => value >= measured,
            Exact => value.to_bits() == measured.to_bits(),
            _ => true,
        }
}

fn source_reads(field: &str, measured: f64, old: f64, reading: attribution::Reading) -> bool {
    if matches!(field, "content-width" | "content-height") {
        departures::reads_extent(measured, old, reading, attribution::Side::Recording)
    } else {
        attribution::reads(measured, old, reading, attribution::Side::Recording)
    }
}

impl Measurement {
    fn parse(s: &str) -> Option<(usize, Self)> {
        Self::parse_separated(s, ':')
    }

    fn parse_separated(s: &str, separator: char) -> Option<(usize, Self)> {
        let mut values = s.split(separator);
        let turn = values.next()?.parse().ok()?;
        let page = values.next()?;
        let id = values.next()?;
        let index = values.next()?;
        let field = values.next()?;
        let old = values.next()?;
        let number = values.next()?;
        let published = values.next()?;
        let reading = values.next()?;
        let control = values.next()?;
        if values.next()? != VERSION || values.next().is_some() {
            return None;
        }
        let measured = number.parse::<f64>().ok()?;
        if published != number && published.parse::<f64>().ok()?.to_bits() != measured.to_bits() {
            return None;
        }
        let row = Self {
            page: u64::from_str_radix(page, 16).ok()?,
            box_id: id.parse().ok()?,
            control: if control == "-" {
                None
            } else {
                Some(u64::from_str_radix(control, 16).ok()?)
            },
            record: index.parse().ok()?,
            field: agreements::Field::named(field)?,
            old: old.parse().ok()?,
            measured,
            reading: if reading == "whole-pixel" {
                attribution::Reading::WholePixel(None)
            } else {
                let kind = attribution::Reading::parse(reading)?;
                if matches!(kind, attribution::Reading::WholePixel(_)) {
                    return None;
                }
                kind
            },
        };
        let valid_reading = match row.field.name() {
            "content-height" | "content-width" => {
                !matches!(row.reading, attribution::Reading::MinimumOffset)
            }
            "overflow x" | "overflow y" => row.reading == attribution::Reading::MinimumOffset,
            _ => row.reading == attribution::Reading::Exact,
        };
        (valid_reading
            && row.record == 0
            && row.old.is_finite()
            && row.measured.is_finite()
            && (row.control.is_none()
                || matches!(row.reading, attribution::Reading::BorderMinimum(_)))
            && match row.reading {
                // A port or line end may lie below the pixel reported by the getter.
                attribution::Reading::BorderMinimum(getter) => {
                    super::anonymous_extent::within_getter(row.measured, f64::from(getter))
                }
                _ => at_measurement(row.field.name(), row.measured, row.reading, row.measured),
            }
            && !source_reads(row.field.name(), row.measured, row.old, row.reading))
        .then_some((turn, row))
    }

    fn encoded(&self, turn: usize) -> String {
        format!(
            "{turn}:{:016x}:{}:{}:{}:{}:{}:{}:{}:{}:{VERSION}",
            self.page,
            self.box_id,
            self.record,
            self.field,
            self.old,
            self.measured,
            self.measured,
            if matches!(self.reading, attribution::Reading::WholePixel(_)) {
                "whole-pixel".into()
            } else {
                self.reading.name()
            },
            self.control
                .map_or_else(|| "-".into(), |digest| format!("{digest:016x}"))
        )
    }

    fn check(&self, page: u64, old: Option<f64>, now: Option<f64>) -> bool {
        self.page == page
            && (old == Some(self.old) || old == now)
            && now.is_some_and(|got| {
                at_measurement(self.field.name(), self.measured, self.reading, got)
            })
    }
}

impl Ledger {
    pub(super) fn load() -> Self {
        Self::read(false)
    }

    fn read(check_mirror: bool) -> Self {
        let source = floor::live(&ledger_path().with_file_name("protected-measurements.tsv"));
        let mut measurements = source
            .lines()
            .filter(|l| !l.starts_with('#'))
            .map(|r| r.split_once('\t').expect("named measurement"))
            .peekable();
        let ledger = floor::live(&ledger_path());
        let mut result = Self::default();
        for line in ledger.lines().skip(1) {
            let (id, rest) = line.split_once('\t').unwrap();
            let has_rows = measurements.peek().is_some_and(|(name, _)| *name == id);
            if !has_rows {
                assert!(
                    !check_mirror || !rest.contains("\tsuperseded="),
                    "{id} has an extra observation"
                );
                continue;
            }
            let (detail, protected) = rest
                .split_once("\tfields=")
                .expect("stored protected fields");
            let mut mirror = detail
                .split_once("\tsuperseded=")
                .map(|(_, rows)| rows)
                .into_iter()
                .flat_map(|rows| rows.split('|'));
            let masks = agreements::RecordedRuns::read(protected);
            let mut turns = ByTurn::new();
            while let Some((_, values)) = measurements.next_if(|(name, _)| *name == id) {
                let (turn, row) = Measurement::parse_separated(values, '\t')
                    .expect("a contradictory pinned measurement");
                assert!(
                    masks.protects(turn, row.box_id, row.record, row.field),
                    "{id} turn {turn} #{} {} lacks a protected source field",
                    row.box_id,
                    row.field
                );
                if check_mirror {
                    assert!(
                        mirror.next().is_some_and(|r| r.len() == values.len()
                            && r.bytes()
                                .zip(values.bytes())
                                .all(|(a, b)| a == b || (a == b':' && b == b'\t'))),
                        "{id} turn {turn} #{} {} differs from its stored observation",
                        row.box_id,
                        row.field
                    );
                }
                let entries = turns.entry(turn).or_default();
                assert!(
                    !entries.iter().any(|m| m.box_id == row.box_id
                        && m.record == row.record
                        && m.field == row.field),
                    "duplicate measurement in {id}"
                );
                entries.push(row);
            }
            result.0.insert(id.into(), turns);
            assert!(
                !check_mirror || mirror.next().is_none(),
                "{id} has an extra observation"
            );
        }
        assert!(
            measurements.next().is_none(),
            "measurement outside the ordered ledger"
        );
        result
    }

    pub(super) fn for_document(&self, id: &str) -> Option<&ByTurn> {
        self.0.get(id)
    }

    pub(super) fn append(&self, id: &str, line: &mut String) {
        if let Some(turns) = self.for_document(id) {
            let rows = turns
                .iter()
                .flat_map(|(&turn, rows)| rows.iter().map(move |r| r.encoded(turn)))
                .collect::<Vec<_>>();
            write!(line, "\tsuperseded={}", rows.join("|")).unwrap();
        }
    }
}

pub(super) fn enforce(
    turn: usize,
    case: &super::Case,
    expected: &Expected,
    frames: &engine::Frames,
    fields: &mut Fields,
    rows: &[Measurement],
) -> Result<(), String> {
    let digest = departures::digest(&departures::page(case));
    let solved = engine::Solved::from_frames(frames);
    for row in rows {
        let node = case.nodes.iter().find(|n| n.id == row.box_id).unwrap();
        let old = value(expected, node, row.field.name());
        let now = solved.field(node.id, measured_name(row.field.name()));
        if !row.check(digest, old, now) {
            let compared = match (row.reading, now) {
                (attribution::Reading::WholePixel(_), Some(extent)) => {
                    super::scroll_size::units(extent)
                        .map(super::scroll_size::getter)
                        .map_or_else(
                            || format!("off-grid extent {extent}"),
                            |n| format!("getter {n} (extent {extent})"),
                        )
                }
                (attribution::Reading::MinimumOffset, Some(offset)) => {
                    format!("offset {} (extent {offset})", offset.trunc())
                }
                (_, Some(value)) => value.to_string(),
                (_, None) => "absent".to_owned(),
            };
            return Err(format!(
                "turn {turn} #{} {} protected {} ({}), solver {compared}",
                node.id,
                row.field,
                row.measured,
                row.reading.name(),
            ));
        }
    }
    for row in rows {
        fields.keep(row.box_id, row.record, row.field);
    }
    Ok(())
}

fn strengthens(old: &str, new: &str) -> bool {
    let (Some((t, a)), Some((u, b))) = (Measurement::parse(old), Measurement::parse(new)) else {
        return false;
    };
    t == u
        && a.page == b.page
        && a.box_id == b.box_id
        && a.record == b.record
        && a.field == b.field
        && a.old == b.old
        && match (a.reading, b.reading) {
            (attribution::Reading::WholePixel(_), attribution::Reading::BorderMinimum(getter)) => {
                a.measured == f64::from(getter)
            }
            (
                attribution::Reading::BorderMinimum(old),
                attribution::Reading::BorderMinimum(new),
            ) => old == new && b.measured >= a.measured,
            (
                attribution::Reading::WholePixel(_) | attribution::Reading::BorderMinimum(_),
                attribution::Reading::Exact,
            ) => a.check(b.page, Some(b.old), Some(b.measured)),
            _ => false,
        }
}

fn protected_rows<'a>(id: &str, prior: &[&str], next: &[&'a str]) -> Vec<String> {
    prior
        .iter()
        .filter(|old| !next.contains(old) && !next.iter().any(|new| strengthens(old, new)))
        .map(|old| format!("{id}: lost protected measurement {old}"))
        .collect()
}

pub(super) fn continuity(old: &str, new: &str, fields: &str) -> Vec<String> {
    fn observations(line: &str) -> Vec<&str> {
        line.split('\t')
            .find_map(|s| s.strip_prefix("superseded="))
            .into_iter()
            .flat_map(|s| s.split('|'))
            .collect()
    }
    let prior = observations(old);
    let next = observations(new);
    if prior == next {
        return Vec::new();
    }
    let id = old.split_once('\t').unwrap().0;
    let mut losses = protected_rows(id, &prior, &next);
    let previous = agreements::Turns::decode(fields);
    for encoded in next.iter().filter(|s| !prior.contains(s)) {
        if !Measurement::parse(encoded).is_some_and(|(turn, m)| {
            previous
                .at(turn)
                .is_some_and(|f| f.protected(m.box_id, m.record, m.field))
        }) {
            losses.push(format!(
                "{id}: measurement outside the protected fields {encoded}"
            ));
        }
    }
    losses
}

fn value(expected: &Expected, node: &super::Node, field: &str) -> Option<f64> {
    let edge = &expected.iter().find(|r| r.0 == node.id)?.1;
    let [t, r, b, l] = super::document::borders(&node.css);
    match field {
        "frame" => Some(1.),
        "overflow x" | "overflow y" => Some(0.),
        "scrollport x" => Some(l),
        "scrollport y" => Some(t),
        "scrollport width" => Some(edge[2]? - l - r),
        "scrollport height" => Some(edge[3]? - t - b),
        _ => edge[agreements::EDGES.iter().position(|f| f.name() == field)?],
    }
}

fn measured_name(field: &str) -> &str {
    if field == "frame" {
        "fragments"
    } else {
        field
    }
}

/// A scroll extent includes the padding box. A border edge can distinguish two
/// fractional extents even when the element's integer getter admits both.
fn observation(
    case: &super::Case,
    boxes: &HashMap<u32, attribution::Measured>,
    id: u32,
    field: &str,
    published: bool,
    line_end: impl FnOnce() -> Option<(f64, u64, String)>,
) -> Result<(f64, attribution::Reading, Option<(u64, String)>), &'static str> {
    let b = &boxes[&id];
    let direct = || attribution::measured_field(b, measured_name(field)).map(|(m, r)| (m, r, None));
    let Some(axis) = ["content-width", "content-height"]
        .iter()
        .position(|&f| f == field)
    else {
        return direct();
    };
    let edge = super::extent_edge::measured(case, boxes, id, axis);
    if let Some((extent, _, attribution::Reading::Exact)) = edge {
        return Ok((extent, attribution::Reading::Exact, None));
    }
    if !published {
        return direct();
    }
    let bound = attribution::Reading::BorderMinimum(b.scroll[axis] as u32);
    let mut strongest = edge.map(|(extent, _, _)| (extent, None));
    if axis == 1 {
        if let Some((end, page, proof)) = line_end() {
            if strongest.as_ref().is_none_or(|(extent, _)| end > *extent) {
                strongest = Some((end, Some((page, proof))));
            }
        }
    }
    if let Some(frame) = b.frame.filter(|_| b.rects == 1) {
        let [near, far] = [[3, 1], [0, 2]][axis];
        let port = frame[axis + 2] - b.border[near] - b.border[far];
        if strongest.as_ref().is_none_or(|(extent, _)| port > *extent) {
            strongest = Some((port, None));
        }
    }
    if let Some((extent, proof)) = strongest {
        return Ok((extent, bound, proof));
    }
    direct()
}

#[test]
#[ignore = "reads the protected fields of every changed turn with the pinned font"]
fn recapture_superseded_fields() {
    let file = std::fs::read_to_string(super::ledger_path()).unwrap();
    let rows: HashMap<_, _> = file
        .lines()
        .filter_map(|s| Some((s.split_once('\t')?.0, s.rsplit_once("\tfields=")?.1)))
        .collect();
    let mut browser = attribution::Browser::start().unwrap();
    let mut table = String::from(HEADER);
    let mut unresolved = 0;
    let mut pending = format!("# browser {VERSION} / pinned Ahem\n# document\tturn\tpage\tbox\tfield\toriginal\tproposed\treading\n");
    let mut probes=format!("# browser {VERSION} / pinned Ahem\n# document / turn / page / owner / text / item control / line control / anonymous item / line end / padding origin / getter\n");
    let mut page_cache = HashMap::new();
    for entry in corpus::inventory() {
        let corpus::Input::Generated(family, seed, rounds, baseline) = entry.input else {
            continue;
        };
        let encoding = super::replaced_inputs::world(family, seed, baseline);

        if baseline {
            page_cache.clear();
        }
        let mut original_seen = false;
        let previous = agreements::Turns::decode(rows[entry.id.as_str()]);
        generated::walk_source(family, seed, rounds, baseline, |turn, case, expected| {
            if encoding.original_turn == Some(turn) {
                assert_eq!(
                    engine::context(case),
                    "replaced",
                    "{} original turn {turn}",
                    entry.id
                );
                original_seen = true;
            }
            let Some(protected) = previous.at(turn) else {
                return;
            };
            let held = case.input_encoding == super::replaced_inputs::Encoding::Kernel;
            let mut denied = 0;
            let candidate;
            let case = if held {
                candidate =
                    super::replaced_inputs::Encoding::Web.apply(attribution::clone_case(case));
                &candidate
            } else {
                case
            };
            let mut fields = Fields::default();
            let frames = engine::frames(case);
            let expected = std::cell::LazyCell::new(expected);
            if let Ok(f) = &frames {
                engine::compare_fields(case, &expected, f, 0., &mut fields);
            }
            let lost = protected.lost_to(&fields);
            if lost.is_empty() {
                assert!(!held, "eligible turn {} {turn}", entry.id);
                return;
            }
            let page = departures::page(case);
            let digest = departures::digest(&page);
            let measured = page_cache.entry(page.clone()).or_insert_with(|| {
                browser
                    .measure(std::slice::from_ref(&page))
                    .unwrap()
                    .pop()
                    .unwrap()
            });
            let solved = frames.as_ref().ok().map(engine::Solved::from_frames);
            for (id, index, field) in lost {
                let node = case.nodes.iter().find(|n| n.id == id).unwrap();
                let old = value(&expected, node, field).unwrap();
                let field_name = measured_name(field);
                let actual = solved.as_ref().and_then(|s| s.field(id, field_name));
                let observation = observation(case, measured, id, field, actual.is_some(), || {
                    super::anonymous_extent::block_end(&mut browser, case, &page, measured, id)
                });
                if let Ok((m, reading, ref probe)) = observation {
                    if !source_reads(field, m, old, reading)
                        && actual.is_some_and(|got| at_measurement(field, m, reading, got))
                    {
                        let control = probe.as_ref().map(|(line_page, proof)| {
                            writeln!(probes, "{}\t{turn}\t{digest:016x}\t{id}\t{proof}", entry.id)
                                .unwrap();
                            *line_page
                        });
                        let observation = Measurement {
                            page: digest,
                            box_id: id,
                            record: index,
                            field: agreements::Field::named(field).unwrap(),
                            old,
                            measured: m,
                            control,
                            reading,
                        };
                        if held {
                            continue;
                        }
                        writeln!(
                            table,
                            "{}\t{}",
                            entry.id,
                            observation.encoded(turn).replace(':', "\t")
                        )
                        .unwrap();
                        continue;
                    }
                }
                if held {
                    let proposed = actual.map_or_else(
                        || format!("{:?}", frames.as_ref().err().unwrap().fields().1),
                        |x| x.to_string(),
                    );
                    let reading = observation
                        .map_or_else(str::to_owned, |(m, r, _)| format!("{m} {}", r.name()));
                    writeln!(
                        pending,
                        "{}\t{turn}\t{digest:016x}\t{id}\t{field}\t{old}\t{proposed}\t{reading}",
                        entry.id
                    )
                    .unwrap();
                    denied += 1;
                    continue;
                }
                println!("unresolved {} {turn} #{id} {field} source {old} solver {actual:?} browser {observation:?}",entry.id);
                unresolved += 1;
            }
            if held && denied == 0 {
                println!("ready to migrate {} {turn}", entry.id);
                unresolved += 1;
            }
        });
        assert!(
            original_seen || encoding.original_turn.is_none(),
            "{} has no recorded source turn",
            entry.id
        );
    }
    println!(
        "superseded {} unresolved {unresolved}",
        table.lines().count() - 1
    );
    assert_eq!(
        unresolved, 0,
        "protected values without a contradictory measurement at the solver's value"
    );
    let probe_path = ledger_path().with_file_name("replaced-scroll-ends.tsv");
    if std::env::var("EXACT_CONTROLS_RECORD").as_deref() == Ok("1") {
        floor::write(&probe_path, &probes);
    } else {
        assert_eq!(floor::live(&probe_path), probes);
    }
    let blockers = ledger_path().with_file_name("replaced-pending.tsv");
    if std::env::var("EXACT_CONTROLS_RECORD").as_deref() == Ok("1") {
        floor::write(&blockers, &pending);
    } else {
        assert_eq!(floor::live(&blockers), pending);
    }
    let path = ledger_path().with_file_name("protected-measurements.tsv");
    if std::env::var("EXACT_CONTROLS_RECORD").as_deref() == Ok("1") {
        fn grouped(text: &str) -> BTreeMap<&str, Vec<String>> {
            let mut rows = BTreeMap::new();
            for line in text.lines().filter(|l| !l.starts_with('#')) {
                let (id, value) = line.split_once('\t').unwrap();
                rows.entry(id)
                    .or_insert_with(Vec::new)
                    .push(value.replace('\t', ":"));
            }
            rows
        }
        floor::refresh_checked(
            &path,
            |_| vec![],
            &[],
            &table,
            |old, new| {
                let new = grouped(new);
                grouped(old)
                    .into_iter()
                    .flat_map(|(id, prior)| {
                        let next = new
                            .get(id)
                            .into_iter()
                            .flatten()
                            .map(String::as_str)
                            .collect::<Vec<_>>();
                        protected_rows(
                            id,
                            &prior.iter().map(String::as_str).collect::<Vec<_>>(),
                            &next,
                        )
                    })
                    .collect()
            },
        )
        .unwrap();
    } else {
        assert_eq!(floor::live(&path), table);
    }
}

#[test]
fn a_protected_height_can_only_move_to_its_pinned_measurement() {
    // A one-unit drift still leaves the world's first difference on another box.
    let old = "world\tdiffers\t#7 x\tfields=0,3=8@1";
    let moved = "world\tdiffers\t#7 x\tfields=0,3=8|1@1";
    assert_eq!(
        agreements::row_losses(old, moved),
        ["world turn 1 #3 height"]
    );
    let encoded = "1:000000000000001e:3:0:height:24:72:72:exact:-:156.0.8078.4";
    let (turn, row) = Measurement::parse(encoded).unwrap();
    let check = |got| row.check(0x1e, Some(24.), Some(got));
    assert!(!check(72. + 1. / 64.));
    assert!(!check(24.));
    assert!(check(72.));
    let admitted = format!("world\tdiffers\t#7 x\tsuperseded={encoded}\tfields=0,3=8@1");
    assert!(agreements::row_losses(old, &admitted).is_empty());
    assert!(!agreements::row_losses(&admitted, old).is_empty());
    assert!(!row.check(0x1f, Some(24.), Some(72.)));
    assert!(!row.check(0x1e, Some(25.), Some(72.)));
    assert!(Measurement::parse(&encoded.replace(":24:72:", ":72:72:")).is_none());
    assert!(Measurement::parse(&encoded.replace(VERSION, "155")).is_none());
    assert!(!continuity(old, &admitted.replace("1:0000", "2:0000"), "0,3=8@1").is_empty());
    let integer = "1:000000000000001e:3:0:content-height:24:72:72:whole-pixel:-:156.0.8078.4";
    assert!(Measurement::parse(&integer.replace(":72:72:", ":72:71.875:")).is_none());
    assert!(Measurement::parse(&integer.replace(":72:72:", ":72.25:72.25:")).is_none());
    let stronger = integer.replace("72:72:whole-pixel", "71.875:71.875:exact");
    let row = |r: &str| format!("world\tdiffers\tsuperseded={r}\tfields=0,3=20@1");
    assert!(agreements::row_losses(&row(integer), &row(&stronger)).is_empty());
    assert!(!agreements::row_losses(&row(&stronger), &row(integer)).is_empty());
    assert!(
        !agreements::row_losses(&row(integer), &row(&integer.replace("72:72", "73:73"))).is_empty()
    );
    let bound =
        "1:000000000000001e:3:0:content-height:30.5:30.5625:30.5625:border-minimum@31:-:156.0.8078.4";
    let (_, measured) = Measurement::parse(bound).unwrap();
    for (got, agrees) in [
        (30.546875, false),
        (30.5625, true),
        (30.578125, true),
        (31.5, false),
    ] {
        assert_eq!(measured.check(0x1e, Some(30.5), Some(got)), agrees);
    }
    let port = integer.replace("72:72:whole-pixel", "12:12:border-minimum@72");
    let (_, measured_port) = Measurement::parse(&port).unwrap();
    assert!(measured_port.check(0x1e, Some(24.), Some(71.875)));
    assert!(agreements::row_losses(&row(integer), &row(&port)).is_empty());
    assert!(!agreements::row_losses(&row(&port), &row(integer)).is_empty());
    let higher = bound.replace("30.5625", "30.578125");
    assert!(agreements::row_losses(&row(bound), &row(&higher)).is_empty());
    assert!(!agreements::row_losses(&row(&higher), &row(bound)).is_empty());
    assert!(Measurement::parse(&bound.replace(":30.5625:border", ":30.75:border")).is_none());
    assert_eq!(turn, 1);
}

#[test]
fn the_replay_refuses_a_publication_one_unit_from_its_witness() {
    use super::{Case, Node};
    let case = |height| Case {
        nodes: vec![Node::view(
            1,
            None,
            format!("width:100px;height:{height}px"),
        )],
        ..Default::default()
    };
    let original = case(72.);
    let digest = departures::digest(&departures::page(&original));
    let expected = vec![(
        1,
        [
            Some(0.),
            Some(0.),
            Some(100.),
            Some(24.),
            Some(100.),
            Some(24.),
        ],
    )];
    let row = Measurement::parse(&format!(
        "1:{digest:016x}:1:0:height:24:72:72:exact:-:{VERSION}"
    ))
    .unwrap()
    .1;
    let mut fields = Fields::default();
    let correct = engine::frames(&original).unwrap();
    enforce(
        1,
        &original,
        &expected,
        &correct,
        &mut fields,
        std::slice::from_ref(&row),
    )
    .unwrap();
    assert!(fields.contains(1, 0, "height"));
    let wrong = engine::frames(&case(72. + 1. / 64.)).unwrap();
    let mut fields = Fields::default();
    assert!(enforce(1, &original, &expected, &wrong, &mut fields, &[row]).is_err());
    assert!(!fields.contains(1, 0, "height"));
    let pixel = Measurement::parse(&format!(
        "1:{digest:016x}:1:0:content-height:24:72:72:whole-pixel:-:{VERSION}"
    ))
    .unwrap()
    .1;
    for (height, agrees) in [(71.875, true), (72. + 1. / 64., true), (72.5, false)] {
        let frames = engine::frames(&case(height)).unwrap();
        let mut fields = Fields::default();
        assert_eq!(
            enforce(
                1,
                &original,
                &expected,
                &frames,
                &mut fields,
                std::slice::from_ref(&pixel)
            )
            .is_ok(),
            agrees
        );
        assert_eq!(fields.contains(1, 0, "content-height"), agrees);
    }
}

#[test]
fn stored_supersessions_are_the_observations_in_the_geometry_ledger() {
    Ledger::read(true);
}

#[test]
#[ignore = "release replay of the original replaced measurement cohort"]
fn replay_measured_documents() {
    let ledger = Ledger::load();
    let mut checked = (0, 0, 0);
    for entry in corpus::inventory() {
        let Some(turns) = ledger.for_document(&entry.id) else {
            continue;
        };
        if super::replaced_inputs::named(&entry.id)
            .original_turn
            .is_none()
        {
            continue;
        }
        let corpus::Input::Generated(family, seed, rounds, baseline) = entry.input else {
            panic!("{}: expected a generated turn", entry.id)
        };
        generated::walk(family, seed, rounds, baseline, |turn, case, expected| {
            if let Some(rows) = turns.get(&turn) {
                let frames = engine::frames(case).expect("a protected layout");
                enforce(
                    turn,
                    case,
                    &expected(),
                    &frames,
                    &mut Fields::default(),
                    rows,
                )
                .unwrap();
                checked.1 += 1;
                checked.2 += rows.len();
            }
        });
        checked.0 += 1;
    }
    assert_eq!(checked.0, 126, "the original replaced measurement cohort");
    println!(
        "{} documents, {} turns, {} measurements",
        checked.0, checked.1, checked.2
    );
}

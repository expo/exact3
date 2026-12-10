//! The real mounted window after each input and each individual size report.
use super::*;
use exact_core::{layout_seam::Constraints, SlotId};
use exact_core_layout::CoreLayoutDriver;
use exact_core_plan::Session;
use exact_plan::{ActionsId, Value};
use std::any::Any;

#[derive(Clone, Copy, Debug, PartialEq)]
enum Place {
    Inside,
    Direct,
    Beside,
}

fn plan(place: Place) -> exact_plan::Plan {
    let list = r#"list listStyle="none" virtualized=true estimated-item-height=24 width=120 height=72 testId="list"
  for key in rows key=key
    view height=(tall ? 37 : 24)"#;
    let mut source = String::from(
        r#"component App:
  state rows = range(36)
  state tall = false
  action resize:
    tall = !tall
  action edit(value: number[]):
    rows = value
  view:
    view:
      column position="relative" width=144 testId="column"
"#,
    );
    let indent = match place {
        Place::Inside => {
            source.push_str(
                "        view\n          view height=9\n          view height=(tall ? 33 : 17)\n",
            );
            "          "
        }
        Place::Direct | Place::Beside => {
            source.push_str("        view height=9\n        view height=(tall ? 33 : 17)\n");
            if place == Place::Direct {
                "        "
            } else {
                "      "
            }
        }
    };
    for line in list.lines() {
        source.push_str(&format!("{indent}{line}\n"));
    }
    source.push_str(&format!("{indent}view height=11\n"));
    contract::compile(&source).unwrap()
}

fn driver<'a>(s: &'a Session) -> &'a CoreLayoutDriver {
    (s.core().layout_driver().unwrap() as &dyn Any)
        .downcast_ref()
        .unwrap()
}

fn check(s: &Session, column: SlotId) -> (usize, Option<(FragmentId, u64, bool)>) {
    let d = driver(s);
    let (job, col) = d.solver_box(column).unwrap();
    let reader = s.reader();
    let live: Vec<_> = (0..).map_while(|i| reader.node_at(i)).collect();
    let mut keys: Vec<_> = live
        .iter()
        .map(|row| Some(d.solver_box(row.id).unwrap().1))
        .collect();
    // Each document root has a synthetic viewport, absent from the published slots.
    let viewport = keys
        .iter()
        .flatten()
        .filter_map(|k| job.tree().parent(*k))
        .find(|k| job.tree().parent(*k).is_none())
        .unwrap();
    keys.push(Some(viewport));
    let mut fresh = World::fresh_tree(job.tree(), &keys, 180).unwrap();
    for (i, row) in live.iter().enumerate() {
        let key = fresh.live(i).unwrap();
        let record = &fresh.scene[&(key, 0)];
        let pos = record.placement.offset;
        let size = record.geometry.size;
        let layout = row.layout.unwrap();
        let r = layout.rect;
        assert_eq!(
            [r.x, r.y, r.width, r.height],
            [
                pos.x.raw(),
                pos.y.raw(),
                size.width.raw(),
                size.height.raw()
            ],
            "slot {:?}",
            row.id
        );
        assert_eq!(
            layout.baseline,
            record.geometry.baselines.first.unwrap_or(size.height).raw()
        );
        job.compare_observations(keys[i].unwrap(), &mut fresh.job, key)
            .unwrap();
    }
    (live.len(), job.accepted_child_layout(col))
}

#[test]
fn a_virtual_window_inside_or_beside_a_resumed_column_matches_fresh() {
    let mut draw = Draw(0x6534_b1fe_5ba1_2c3d);
    for place in [Place::Inside, Place::Direct, Place::Beside] {
        let p = plan(place);
        let mut s = exact_core_link::boot(
            &p,
            1,
            Constraints::new(180 * 64, 400 * 64),
            exact_core_plan::StyleColumn::Web,
        )
        .unwrap();
        let column = s.target("column").unwrap();
        let list = s.target("list").unwrap();
        let (_, mut previous) = check(&s, column);
        let (mut resumes, mut checks, mut boxes) = (0, 0, 0);
        let mut compare = |s: &Session| {
            let (count, now) = check(s, column);
            boxes += count;
            checks += 1;
            if let (Some((a, run, true)), Some((b, next, true))) = (previous, now) {
                resumes += usize::from(a != b && run == next);
            }
            previous = now;
        };
        let mut keys: Vec<i32> = (0..36).collect();
        for turn in 0..64 {
            match turn % 4 {
                1 => {
                    let at = draw.pick(keys.len());
                    let key = keys.remove(at);
                    let to = draw.pick(keys.len() + 1);
                    keys.insert(to, key);
                }
                2 => {
                    let at = draw.pick(keys.len());
                    keys.remove(at);
                }
                3 => {
                    let at = draw.pick(keys.len() + 1);
                    keys.insert(at, 36 + turn);
                }
                _ => (),
            }
            if turn % 4 == 0 {
                s.action(ActionsId(0), &[]).unwrap();
            } else {
                s.action(
                    ActionsId(1),
                    &[Value::list(
                        keys.iter().map(|&k| Value::Number(k.into())).collect(),
                    )],
                )
                .unwrap();
            }
            compare(&s);
            let mut offset = draw.pick(s.window_position(list).unwrap().1 as usize + 1) as f64;
            for pass in 0..10 {
                let report = s.report_window(list, offset).unwrap();
                compare(&s);
                if report.measured && report.offset == offset {
                    break;
                }
                assert!(pass < 9);
                offset = report.offset;
            }
        }
        println!("{place:?} {checks} prefixes, {boxes} frames, {resumes} column resumes");
        assert_eq!(resumes > 0, place != Place::Direct);
    }
}

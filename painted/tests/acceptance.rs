use exact_kernel::Kernel;
use exact_scene::{Facts, Producer, Snapshot};
use std::path::Path;

fn boot(path: &str) -> support::Harness {
    support::boot(path)
}
fn whole(kernel: &Kernel) -> exact_scene::Revision {
    Producer::new(1, 1)
        .unwrap()
        .publish(kernel, &Facts::default())
        .unwrap()
        .unwrap()
}
#[test]
fn reads_the_paint_order_fixtures() {
    for path in [
        "contract/corpus/z-index.contract",
        "contract/corpus/sticky.contract",
    ] {
        let runner = boot(path);
        let r = whole(runner.kernel());
        let mut s = Snapshot::default();
        s.apply(&r).unwrap();
        exact_painted::read(&s).unwrap();
    }
}
// ac97ba7 adds two 16-byte TextStyle rows. 1267fda adds a route to Entry,
// growing it from 32 to 40 bytes: one in the list, two in detail (431/721 before).
fn notes_bytes(r: &exact_scene::Revision, detail: bool) -> Result<(), String> {
    let (ceiling, before) = if detail { (769, 721) } else { (471, 431) };
    let added = r.typography.len() * std::mem::size_of::<exact_scene::TextStyle>()
        + r.entries.len() * (std::mem::size_of::<exact_scene::Entry>() - 32);
    if r.size() > ceiling || r.size() - added > before {
        Err(format!(
            "notes snapshot: {} bytes, ceiling {ceiling}; reduce scene growth",
            r.size()
        ))
    } else {
        Ok(())
    }
}
#[test]
fn snapshot_bytes() {
    let runner = boot("apps/hello/app.contract");
    assert_eq!(whole(runner.kernel()).size(), 115);
    println!("hello whole bytes {}", whole(runner.kernel()).size());
    let plan = contract::compile_path(
        &Path::new(env!("CARGO_MANIFEST_DIR")).join("../apps/notes/app.contract"),
    )
    .unwrap();
    let mut e = exact_core_engine::CoreEngine::new(
        plan,
        1,
        exact_core_engine::HostInputs {
            viewport: exact_engine_api::Viewport {
                width: 390.,
                height: 844.,
                font: 17.,
            },
            platform: Box::new(support::Mono),
            column: exact_kernel::style::metrics::column(),
        },
    )
    .unwrap();
    use exact_engine_api::*;
    e.open("/").unwrap();
    let work = e.take_work();
    let body =
        std::fs::read(Path::new(env!("CARGO_MANIFEST_DIR")).join("../apps/notes/data/notes.json"))
            .unwrap();
    e.deliver(
        &work[0].capability,
        Reply::Response {
            status: 200,
            headers: vec![],
            body,
        },
    );
    let r = e.take_revision().unwrap().unwrap();
    notes_bytes(&r, false).unwrap();
    let mut seeded = r.clone();
    seeded.utf8.push(0);
    assert!(notes_bytes(&seeded, false).is_err());
    seeded.utf8.pop();
    seeded.utf8.pop();
    assert!(notes_bytes(&seeded, false).is_ok());
    println!(
        "notes Paint={} PaintOrder={} TextColour={}",
        r.paints.len() * std::mem::size_of::<exact_scene::Paint>(),
        r.stacking.len() * std::mem::size_of::<exact_scene::PaintOrder>(),
        r.colours.len() * std::mem::size_of::<exact_scene::TextColour>()
    );
    println!(
        "notes whole bytes {} nodes {} text {} fonts {} labels {} entries {} utf8 {} children {}",
        r.size(),
        r.nodes.len() * 40,
        r.texts.len() * 12,
        r.fonts.len() * 8,
        r.labels.len() * 12,
        r.entries.len() * std::mem::size_of::<exact_scene::Entry>(),
        r.utf8.len(),
        r.children.len() * 4
    );
}

#[test]
fn notes_tables_measurement() {
    let plan = contract::compile_path(
        &Path::new(env!("CARGO_MANIFEST_DIR")).join("../apps/notes/app.contract"),
    )
    .unwrap();
    let mut e = exact_core_engine::CoreEngine::new(
        plan,
        1,
        exact_core_engine::HostInputs {
            viewport: exact_engine_api::Viewport {
                width: 390.,
                height: 844.,
                font: 17.,
            },
            platform: Box::new(support::Mono),
            column: exact_kernel::style::metrics::column(),
        },
    )
    .unwrap();
    use exact_engine_api::*;
    e.open("/").unwrap();
    let list_body =
        std::fs::read(Path::new(env!("CARGO_MANIFEST_DIR")).join("../apps/notes/data/notes.json"))
            .unwrap();
    let work = e.take_work();
    e.deliver(
        &work[0].capability,
        Reply::Response {
            status: 200,
            headers: vec![],
            body: list_body,
        },
    );
    for detail in [false, true] {
        if detail {
            let Answered::Node(Some(node)) = e
                .sync(Question::Find {
                    test_id: "row-2".into(),
                })
                .unwrap()
            else {
                panic!("row-2 is present");
            };
            e.post(Event::Press { node });
            e.run();
            let detail_body = std::fs::read(
                Path::new(env!("CARGO_MANIFEST_DIR")).join("../apps/notes/data/note-2.json"),
            )
            .unwrap();
            let work = e.take_work();
            e.deliver(
                &work[0].capability,
                Reply::Response {
                    status: 200,
                    headers: vec![],
                    body: detail_body,
                },
            );
        }
        let r = e.take_revision().unwrap().unwrap();
        let _ = e.acknowledge(exact_scene::Acknowledgement::new(
            r.header.session,
            r.header.revision,
            r.header.generation,
        ));
        notes_bytes(&r, detail).unwrap();
        assert!(r.clips.is_empty());
        println!("{} total={} header={} nodes={} text={} fonts={} labels={} entries={} paint={} order={} colours={} clips={} utf8={} children={}",
            if detail { "detail" } else { "list" }, r.size(), std::mem::size_of::<exact_scene::Header>(),
            r.nodes.len()*40, r.texts.len()*12, r.fonts.len()*8, r.labels.len()*12,
            r.entries.len()*std::mem::size_of::<exact_scene::Entry>(), r.paints.len()*92, r.stacking.len()*24, r.colours.len()*12, r.clips.len()*20,
            r.utf8.len(), r.children.len()*4);
    }
}
mod support;

use super::*;
use crate::test_dom::TestDom as WebDom;
use exact_engine_api::host_seams::web_runtime::DomOp as Op;
use exact_scene_schema::dom::Offer;
use exact_scene_schema::NodeType;
use exact_style_api::css::StyleValue;
use exact_style_api::StyleId;
use std::time::Instant;

struct Count<const REPEAT: bool> {
    pack: Pack<{ !0 }>,
    reads: usize,
}

impl<const REPEAT: bool> Sink for Count<REPEAT> {
    const TABLES: u32 = !0;
    fn read_colour(&mut self, read: impl Fn() -> ColorValue) -> ColorValue {
        if REPEAT {
            std::hint::black_box(read());
            self.reads += 1;
        }
        self.reads += 1;
        read()
    }

    fn roots(&mut self, roots: Vec<u32>) -> Refusal {
        self.pack.roots(roots)
    }

    fn item(&mut self, item: Item) -> Refusal {
        self.pack.item(item)
    }

    fn row<R: Side>(&mut self, row: R, text: String) -> Refusal {
        self.pack.row(row, text)
    }
}

fn check<const REPEAT: bool>(rows: u32, value: &str) -> Refusal {
    let mut kernel = WebDom::with_monospace();
    let mut patch = StyleProps::default();
    patch.set_dynamic(StyleId::BackgroundColor, &StyleValue::Text(value.into())).unwrap();
    let mut ops = vec![Op::CreateView { id: 1, node_type: NodeType::View }];
    for id in 2..=rows + 1 {
        ops.push(Op::CreateView { id, node_type: NodeType::View });
        ops.push(Op::SetStyle { id, patch: Box::new(patch.clone()) });
    }
    ops.push(Op::SetChildren { id: 1, children: (2..=rows + 1).collect() });
    ops.push(Op::AttachRoot { id: 1 });
    kernel.commit(&ops).unwrap();
    kernel.compute_layout(1, Offer::definite(390., 844.)).unwrap();
    let mut sink = Count::<REPEAT> { pack: Pack(Revision::default()), reads: 0 };
    let start = Instant::now();
    walk_into(&kernel, &Facts::default(), &mut sink)?;
    let count = sink.reads;
    println!("{rows} rows, {count} colour reads, {:?} ({value})", start.elapsed());
    assert_eq!(sink.pack.0.paints.len(), rows as usize);
    assert_eq!(
        sink.pack.0.colour_roles.len(),
        if value == "-exact-fill" { rows as usize } else { 0 }
    );
    // The document root reads its transparent background once as well.
    if count != rows as usize + 1 {
        return Err(format!("one read per row and the root: {count} reads for {rows} rows"));
    }
    Ok(())
}

#[test]
fn colour_reads_stay_at_one_per_authored_background() {
    for rows in [1, 64] {
        for value in ["red", "-exact-fill"] {
            check::<false>(rows, value).unwrap();
        }
    }
}

#[test]
fn seeded_rereading_each_colour_exceeds_the_same_bound() {
    for rows in [1, 64] {
        let refused = check::<true>(rows, "-exact-fill").unwrap_err();
        assert_eq!(
            refused,
            format!("one read per row and the root: {} reads for {rows} rows", 2 * (rows + 1))
        );
        println!("seed refused: {refused}");
    }
}

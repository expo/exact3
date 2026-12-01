//! A refused turn forgets the runtime font lists it interned, from the interner's lists and its
//! map from a list to its id, and the kernel's table of system stacks says only those kept: the
//! next new list takes the id it would have had had the refused turn never run, and refused
//! turns of ever new names grow neither table (LLP 1196 D1b item 6).
use super::*;
use std::cell::Cell;

thread_local! {
    /// The seed, for the test's own thread: a refused turn keeps the lists it interned.
    pub(super) static KEPT: Cell<bool> = const { Cell::new(false) };
    /// The seed, for the test's own thread: a refused turn cuts the lists it interned and
    /// keeps each one's entry in the map from a list to its id.
    pub(crate) static IDS_KEPT: Cell<bool> = const { Cell::new(false) };
}

struct NoData;
impl DataSource for NoData {
    fn query(&mut self, source: &str, _: &[Value]) -> Result<Value, DataError> {
        Err(DataError::UnknownSource(source.into()))
    }
}

const SOURCE: &str = r#"component App
  state family = "Arial"
  action pick(name: string)
    family = name
  view
    column
      text "Mmmm" font-family=family testId="sample"
"#;

/// Every commit's tree refused, as a host's check refuses a tree it cannot show.
const REFUSE: TreeCheck = TreeCheck {
    asks: |_, _| true,
    check: |_, _, _| Err(exact_kernel::KernelError::DocumentCommit("refused")),
};

/// What refused picks leave: the interner's lists and its map from a list to its id.
type Interned = (Vec<String>, Vec<(String, u16)>);

/// Refused picks, `Menlo` first, then names never picked before.
const REFUSED: [&str; 3] = ["Menlo", "Courier", "Monaco"];

/// The interner's tables and the kernel's stack count after refused picks of [`REFUSED`], and
/// the stacks the sample's family takes at accepted picks of `Georgia` and `Menlo` after them.
fn picks() -> (Interned, usize, [u16; 2]) {
    let plan = contract::compile(SOURCE).unwrap();
    let kernel = Kernel::with_monospace();
    let mut r = Runner::boot(plan, NoData, kernel, Default::default(), "/").unwrap();
    r.set_tree_check(Some(REFUSE));
    for name in REFUSED {
        assert!(r.act("pick", vec![Value::str(name)]).is_err());
    }
    let interned = (r.runtime_font_stacks(), r.runtime_font_ids());
    let refused = (interned, r.kernel().system_stack_count());
    r.set_tree_check(None);
    let mut family = |name| {
        r.act("pick", vec![Value::str(name)]).unwrap();
        let k = r.kernel();
        let sample = k.node_by_key(k.find_by_test_id("sample")[0]).unwrap();
        sample.style.font_family
    };
    let families = [family("Georgia"), family("Menlo")];
    (refused.0, refused.1, families)
}

#[test]
fn a_refused_turn_keeps_no_font_list_it_interned() {
    let compiled = contract::compile(SOURCE).unwrap().stacks.len();
    let ((lists, ids), stacks, families) = picks();
    assert_eq!(lists, ["Arial"]);
    assert_eq!(ids, [("Arial".to_string(), compiled as u16)]);
    assert_eq!(stacks, compiled + 1);
    // Georgia takes the id after Arial, and Menlo, forgotten, the one after Georgia.
    assert_eq!(families.map(usize::from), [compiled + 1, compiled + 2]);
    KEPT.set(true);
    let seeded = picks();
    KEPT.set(false);
    let mut kept = vec!["Arial"];
    kept.extend(REFUSED);
    assert_eq!(seeded.0 .0, kept, "the seed went unnoticed");
    assert_ne!(seeded.2, families, "the seed went unnoticed");
    IDS_KEPT.set(true);
    let seeded = picks();
    IDS_KEPT.set(false);
    assert_eq!(seeded.0 .0, ["Arial"]);
    assert_ne!(seeded.0 .1, ids, "the seed went unnoticed");
}

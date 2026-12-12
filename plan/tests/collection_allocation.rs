use exact_plan::{
    asm::Asm,
    builder::PlanBuilder,
    bytes::{Reader, Writer},
    collection::{Admission, CollectionPlan, Declaration, Error, KEY_ASCENDING, ORIGIN},
    BindingKind, BindingsRow, FieldsId, PlanError, RegionKind, TypeKind, Value,
};
use std::{
    alloc::{GlobalAlloc, Layout, System},
    cell::Cell,
    num::NonZeroU32,
};

struct ProbeAllocator;

thread_local! {
    static WATCH: Cell<(usize, usize)> = const { Cell::new((0, 0)) };
}

#[global_allocator]
static ALLOCATOR: ProbeAllocator = ProbeAllocator;

unsafe impl GlobalAlloc for ProbeAllocator {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        let _ = WATCH.try_with(|watch| {
            let (size, count) = watch.get();
            if size == usize::MAX || layout.size() == size {
                watch.set((size, count + 1));
            }
        });
        unsafe { System.alloc(layout) }
    }

    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        unsafe { System.dealloc(ptr, layout) }
    }
}

#[test]
fn straight_line_code_needs_no_jump_storage() {
    let mut b = PlanBuilder::new(1, 1);
    let code = b.constant(&Value::Number(1.0));
    let plan = b.finish().unwrap();
    WATCH.with(|watch| watch.set((usize::MAX, 0)));
    let result = plan.check_code(code);
    let (_, allocations) = WATCH.with(|watch| watch.replace((0, 0)));
    assert_eq!((result, allocations), (Ok(()), 0));
}

#[test]
fn site_count_is_bounded_by_bytes_before_allocation() {
    let cases = [8, 64, 1_000_000].map(|rows| {
        let count = rows * 2;
        let mut block = Writer::default();
        block.u8(1);
        block.string("notes");
        block.u32(0);
        block.u32(0);
        block.u8(ORIGIN);
        block.u8(1);
        block.u8(KEY_ASCENDING);
        block.u32(0);
        block.f64(48.0);
        for slot in [0, 1, 2] {
            block.u32(slot);
        }
        block.u32(count);
        block.bytes(&vec![0; rows as usize * 25]);
        let block = block.into_vec();
        let mut envelope = Writer::default();
        envelope.bytes(exact_plan::collection::MAGIC);
        envelope.u64(exact_plan::collection::DIGEST);
        envelope.u32(block.len() as u32);
        envelope.bytes(&block);
        let bytes = envelope.into_vec();

        // Result's iterator grows the vector to at least this capacity when
        // reading the available rows before detecting the shortfall.
        let allocation_size = (rows as usize).next_power_of_two()
            * std::mem::size_of::<exact_plan::collection::WriteSite>();
        let started = std::time::Instant::now();
        WATCH.with(|watch| watch.set((allocation_size, 0)));
        let result = CollectionPlan::decode(&bytes, Admission::Open);
        let (_, allocations) = WATCH.with(|watch| watch.replace((0, 0)));
        println!(
            "{rows} rows, {count} announced, {allocations} site allocations at {allocation_size} bytes, {:?}",
            started.elapsed()
        );
        (count, result, allocations)
    });
    for (count, result, allocations) in cases {
        assert_eq!(
            (result, allocations),
            (
                Err(Error::Collection {
                    name: "notes".into(),
                    reason: exact_plan::collection::Refusal::Declaration(PlanError::BadCount(
                        count
                    )),
                }),
                0
            ),
            "{count} announced sites"
        );
    }
}

#[test]
#[ignore = "the ordinary decoder needs a contiguous v6 body with the region kind restored"]
fn damaged_tail_allocates_no_full_body_copy() {
    let mut b = PlanBuilder::new(1, 1);
    let string = b.primitive(TypeKind::String);
    let shape = b.record("Note", &[("id", string)]);
    b.list_with_maximum(shape, NonZeroU32::new(2));
    let enabled = b.constant(&Value::Bool(true));
    let disabled = b.constant(&Value::Bool(false));
    let pitch = b.constant(&Value::Number(48.0));
    let none = b.constant(&Value::Option(None));
    let bool_ty = b.primitive(TypeKind::Bool);
    let failure_ty = b.record(
        "Failure",
        &[("code", string), ("message", string), ("reason", string)],
    );
    let failure_ty = b.option(failure_ty);
    let pending = b.slot("notes.pending", bool_ty, enabled);
    let current = b.slot("notes.current", bool_ty, disabled);
    let failure = b.slot("notes.failure", failure_ty, none);
    let list = b.node(
        4,
        None,
        None,
        0,
        &[
            BindingsRow {
                kind: BindingKind::Prop,
                id: 37, // Virtualized
                expr: enabled,
                written: true,
            },
            BindingsRow {
                kind: BindingKind::Prop,
                id: 79, // Estimated item height
                expr: pitch,
                written: true,
            },
        ],
        &[],
        None,
    );
    let mut empty = Asm::new();
    empty.list(0);
    let empty = b.code(empty);
    let mut key = Asm::new();
    key.load_item(0).field(0);
    let key = b.code(key);
    let (region, _) = b.region(RegionKind::Each, Some(list), None, 0, empty, key, 1);
    let declaration = Declaration {
        name: "notes".into(),
        shape,
        key: FieldsId(0),
        authority: ORIGIN,
        order: vec![KEY_ASCENDING],
        region,
        pitch: 48.0,
        pending,
        current,
        failure,
        sites: Default::default(),
        entities: vec![String::new()],
        served: None,
    };
    let mut plan = b.finish().unwrap();
    // Distinguish one body-sized allocation from the smaller decoder allocations.
    plan.data.to_mut().resize(8192, 0);
    let bytes = CollectionPlan::encode(&plan, &[declaration]).unwrap();
    let mut reader = Reader::new(&bytes);
    reader.bytes(12).unwrap();
    let declaration_len = reader.u32().unwrap();
    reader.bytes(declaration_len as usize).unwrap();
    let length_at = reader.position();
    let damaged_len = reader.u32().unwrap() - 1;
    let body = reader.bytes(damaged_len as usize).unwrap();
    let mut input = Writer::default();
    input.bytes(&bytes[..length_at]);
    input.u32(damaged_len);
    input.bytes(body);
    let input = input.into_vec();

    WATCH.with(|watch| watch.set((damaged_len as usize, 0)));
    let result = CollectionPlan::decode(&input, Admission::Open);
    let (_, allocations) = WATCH.with(|watch| watch.replace((0, 0)));
    assert_eq!(
        result,
        Err(Error::Format(PlanError::Truncated {
            needed: 4,
            available: 3,
        }))
    );
    assert_eq!(allocations, 0, "{damaged_len}-byte body-sized allocations");
}

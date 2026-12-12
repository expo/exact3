//! A layout too large for its layer is refused, naming the file and the
//! manifest's layer size, before a pixel of its sheet is held (LLP 1183.006
//! B4): this binary's allocator records the largest request each thread makes
//! and refuses any past a cap, as a machine out of memory would.

mod common;

use common::encode::{png_of_stream, rgba_png, zlib, Deflate};
use common::game::declared;
use exact_game_asset_bake::{bake, Inputs, Memo, Seeds};
use std::alloc::{GlobalAlloc, Layout, System};
use std::cell::Cell;

/// Past this, a request is refused.
const CAP: usize = 256 << 20;

struct Capped;

thread_local! {
    static LARGEST: Cell<usize> = const { Cell::new(0) };
}

unsafe impl GlobalAlloc for Capped {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        // `try_with`: the thread's own storage may be gone as it ends.
        let _ = LARGEST.try_with(|l| l.set(l.get().max(layout.size())));
        if layout.size() > CAP {
            return std::ptr::null_mut();
        }
        // SAFETY: the layout is the caller's, passed through unchanged.
        unsafe { System.alloc(layout) }
    }
    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        // SAFETY: `ptr` came from `System.alloc` with this layout.
        unsafe { System.dealloc(ptr, layout) }
    }
}

#[global_allocator]
static CAPPED: Capped = Capped;

fn one(file: Vec<u8>, settings: String) -> Inputs {
    let files = vec![
        ("art/big.png".to_string(), file),
        ("art/big.png.import".to_string(), settings.into_bytes()),
    ];
    Inputs {
        root: "assets".into(),
        files,
        declared: vec![declared("art/big.png", 1, &[], 1)],
        named: Vec::new(),
        hz: 60,
    }
}

/// A 16,384-pixel square cut into one-pixel cells, each bordered: a sheet of
/// 49,152 pixels square. And a 256-pixel square cut by 16,384 named
/// rectangles, each the whole picture, shelved in a layer 1,024 wide.
fn cases() -> [(&'static str, Inputs); 2] {
    let rects: String = (0..16_384)
        .map(|i| format!("rect \"r{i}\" 0 0 256 256\n"))
        .collect();
    let large = png_of_stream(16_384, 16_384, &zlib(&[0; 64], Deflate::Fixed));
    let rgba = vec![200u8; 256 * 256 * 4];
    [
        (
            "fine grid",
            one(large, "grid 16384 16384\nfilter linear\n".into()),
        ),
        (
            "many rectangles",
            one(rgba_png(256, 256, &rgba), rects + "filter linear\n"),
        ),
    ]
}

/// The refusal's text and the largest request the bake made.
fn refusal(i: &Inputs, seeds: Seeds) -> (String, usize) {
    LARGEST.with(|l| l.set(0));
    let got = bake(i, &Memo::default(), seeds);
    let largest = LARGEST.with(Cell::get);
    let text = match got {
        Ok(_) => "baked".into(),
        Err(r) => r
            .iter()
            .map(|r| r.to_string())
            .collect::<Vec<_>>()
            .join("\n"),
    };
    (text, largest)
}

/// The bound, stated before the run: no request past 16 MiB, where the sheet
/// would ask for gigabytes.
const BOUND: usize = 16 << 20;

#[test]
fn a_layout_larger_than_its_layer_is_refused_before_its_sheet_is_held() {
    for (name, i) in cases() {
        let (text, largest) = refusal(&i, Seeds::default());
        assert!(
            text.starts_with("assets/art/big.png:0: A-layout") && text.contains("`layer 1024`"),
            "{name}: {text}"
        );
        assert!(largest < BOUND, "{name}: a request of {largest} bytes");
    }
}

#[cfg(debug_assertions)]
#[test]
fn seeded_the_refusal_after_the_sheet_is_held_is_refused() {
    let seeds = Seeds::seeded(exact_game_asset_bake::Seed::RefusedAfterHeld);
    for (name, i) in cases() {
        let (_, largest) = refusal(&i, seeds);
        assert!(largest > BOUND, "{name}: a request of {largest} bytes");
    }
}

use exact_core::{
    window2d::{CellCoord, Window2D},
    CoreFault,
};

#[test]
fn window2d_enforces_o_viewport_realization_quiet_scroll_and_proportional_deltas() {
    // 100,000 rows x 100 cols with 1 sticky header row and 1 sticky leading col.
    let mut win = Window2D::new(100_000, 100, 1, 1).unwrap();

    // Initial viewport: rows 10..20 (10 rows), cols 5..10 (5 cols) plus sticky 0.
    let d0 = win.scroll_step(10..20, 5..10).unwrap();
    assert!(d0.woke_engine);
    // Realized cells strictly O(viewport): (1 + 10) * (1 + 5) = 66, never 10,000,000.
    assert_eq!(win.realized_count(), 66);
    assert_eq!(d0.entered.len(), 66);
    assert!(d0.left.is_empty());
    let sticky_corner = win.cell_id(CellCoord { row: 0, col: 0 }).unwrap();
    let kept_cell = win.cell_id(CellCoord { row: 15, col: 7 }).unwrap();

    // LLP 1172.002 E1: quiet scroll frame wakes no engine and sends no batch.
    let quiet = win.scroll_step(10..20, 5..10).unwrap();
    assert!(!quiet.woke_engine);
    assert!(quiet.entered.is_empty());
    assert!(quiet.left.is_empty());
    assert_eq!(win.version(), 1);

    // LLP 1172.002 E3: scrolling down by 1 row touches strictly 6 departing + 6 arriving cells.
    let step_row = win.scroll_step(11..21, 5..10).unwrap();
    assert!(step_row.woke_engine);
    assert_eq!(step_row.left.len(), 6);
    assert_eq!(step_row.entered.len(), 6);
    assert_eq!(win.realized_count(), 66);
    // Sticky header and intersection cell retain exact identities.
    assert_eq!(
        win.cell_id(CellCoord { row: 0, col: 0 }),
        Some(sticky_corner)
    );
    assert_eq!(win.cell_id(CellCoord { row: 15, col: 7 }), Some(kept_cell));

    // Scrolling right by 1 col touches strictly 11 departing + 11 arriving cells.
    let step_col = win.scroll_step(11..21, 6..11).unwrap();
    assert_eq!(step_col.left.len(), 11);
    assert_eq!(step_col.entered.len(), 11);
    assert_eq!(win.realized_count(), 66);
    assert_eq!(
        win.cell_id(CellCoord { row: 0, col: 0 }),
        Some(sticky_corner)
    );
}

#[test]
fn seeded_window2d_refuses_out_of_bounds_ranges_and_sticky_overflow() {
    assert_eq!(
        Window2D::new(10, 5, 11, 0).unwrap_err(),
        CoreFault::OutOfBounds
    );
    let mut win = Window2D::new(10, 5, 1, 1).unwrap();
    assert_eq!(
        win.scroll_step(0..11, 0..3).unwrap_err(),
        CoreFault::OutOfBounds
    );
    assert_eq!(
        win.scroll_step(5..3, 0..3).unwrap_err(),
        CoreFault::OutOfBounds
    );
    assert_eq!(
        win.scroll_step(0..5, 0..6).unwrap_err(),
        CoreFault::OutOfBounds
    );
}

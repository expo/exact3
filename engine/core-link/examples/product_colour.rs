//! The release product of `tests/fixtures/colour.contract`, linked with its emitted links.
#[path = "../tests/fixtures/products/run.rs"]
mod run;
fn main() {
    run::product!(
        include!("../tests/fixtures/products/colour.expr"),
        |session| {
            let row = session.reader().node_at(0).unwrap();
            let [_, _, width, height] = session.core().host_frame(&row);
            let paint = session
                .style_reader()
                .paint(0, &row, [width, height])
                .unwrap();
            assert_eq!(paint.borders[0], Some([0x334455ff; 2]));
            assert_eq!(paint.corners[3], [4.; 2]);
        }
    );
}

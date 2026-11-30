//! The release product of `tests/fixtures/products/style.contract`, linked with its emitted links.
#[path = "../tests/fixtures/products/run.rs"]
mod run;
fn main() {
    run::product!(
        include!("../tests/fixtures/products/style.expr"),
        |session| {
            let row = session.reader().node_at(0).unwrap();
            let [_, _, width, height] = session.core().host_frame(&row);
            let paint = session
                .style_reader()
                .paint(0, &row, [width, height])
                .unwrap();
            let tinted = session.reader().node_at(1).unwrap();
            let paint_role = session.style_reader().paint(1, &tinted, [4., 4.]).unwrap();
            assert_eq!(paint_role.roles[0], 1);
            assert_eq!(paint_role.corners[3], [4.; 2]);
            let leaf = session.reader().node_at(2).unwrap();
            let style = session.core().computed_style(leaf.id).unwrap();
            assert_eq!((style.text.face.slant, style.text.face.numeric), (1, 1));
            assert_eq!(style.text.start.line_height(16.), Some(24.));
            assert_eq!(
                paint.shadows[0].geometry,
                [2f32, 3., 4., 0.].map(f32::to_bits)
            );
            assert_eq!(
                paint.tint,
                Some(exact_core_plan::paint::Tint::Pair([0x123456ff; 2]))
            );
            assert_eq!(paint.object_fit, 2);
            assert_eq!(paint.background, [0x123456ff, 0xabcdefff]);
            assert_eq!(paint.corners[1], [width / 4., height / 4.]);
        }
    );
}

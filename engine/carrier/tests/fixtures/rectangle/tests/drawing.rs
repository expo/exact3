use exact_canvas_fixture::Rectangle;
use exact_engine_api::host_seams::exact_canvas::{list, Context2d, DrawError, Frame};
use exact_engine_api::host_seams::{DataSource, Value};
use std::thread;

#[test]
fn the_rectangle_records_its_argument_and_refuses_a_negative_radius() {
    let owner = thread::current().id();
    thread::spawn(move || {
        let mut rectangle = Rectangle::new(owner);
        assert_eq!(rectangle.canvas_surfaces(), [("rectangle".into(), 1)]);
        let frame = Frame {
            width: 20.,
            height: 10.,
            pixel_width: 40,
            pixel_height: 20,
            scale: 2.,
            ..Frame::default()
        };
        let context = Context2d::new();
        let args = [Value::Number(5.)];
        assert!(rectangle
            .draw_2d("rectangle", &args, &context, &frame)
            .unwrap());
        let lists = context.take_lists();
        let [drawing] = lists.as_slice() else {
            panic!("expected one recorded drawing");
        };
        let records = list::records(drawing).unwrap();
        assert_eq!(records[0].at(4), 1.);
        assert_eq!(records[1].op.name(), "FillRect");
        assert_eq!(records[1].at(2), 5.);

        let invalid = [Value::Number(-1.)];
        let error = rectangle
            .draw_2d("rectangle", &invalid, &Context2d::new(), &frame)
            .unwrap_err();
        assert!(matches!(error, DrawError::Dom(error) if error.name == "IndexSizeError"));
    })
    .join()
    .unwrap();
}

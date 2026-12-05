#![cfg(exact_canvas_draw)]

use exact_canvas_fixture::Rectangle;
use exact_engine_api::host_seams::{exact_canvas::list, Value};
use exact_engine_api::*;
use exact_engine_carrier::{DrawCarrier, DrawWork};
use std::sync::mpsc;
use std::thread;
use std::time::Duration;

fn request(version: u64, surface: &str, width: f64) -> DrawWork<u64> {
    DrawWork::Draw(DrawRequest {
        capability: version,
        identity: DrawIdentity {
            session: 7,
            incarnation: DrawSession::new(7).advance().stamp().clone(),
            node: 3,
            generation: 1,
            version,
        },
        surface: surface.into(),
        args: Value::list(vec![Value::Number(width)]).to_bytes(),
        names: vec![],
        content: DrawBox {
            x: 0.,
            y: 0.,
            width: 20.,
            height: 10.,
        },
        environment: DrawEnvironment::default(),
        scale: 2.,
        time_ms: 10.,
        mounted_ms: 0.,
        cause: DrawCause::Mount,
        recorder: 1,
    })
}

#[test]
fn the_carrier_posts_typed_draw_results_from_the_abi() {
    let owner = thread::current().id();
    let (tell, hear) = mpsc::channel();
    let carrier = DrawCarrier::start(
        move || Rectangle::new(owner),
        move |cap, reply| tell.send((cap, reply)).unwrap(),
    )
    .unwrap();
    let next = || hear.recv_timeout(Duration::from_secs(5)).unwrap();
    for (version, offset) in [(1, 1.), (2, 2.), (3, 1.)] {
        if version == 3 {
            carrier.post(DrawWork::Retire(1)).unwrap();
        }
        carrier.post(request(version, "rectangle", 5.)).unwrap();
        let (key, reply) = next();
        assert_eq!(key, version);
        let Reply::Drawn(Ok(list)) = reply else {
            panic!("expected a recorded rectangle, got {reply:?}");
        };
        assert!(list.wants_frame);
        let records = list::records(&list.lists[0]).unwrap();
        assert_eq!(records[0].at(4), offset);
        assert_eq!(records[1].op.name(), "FillRect");
        assert_eq!(records[1].at(2), 5.);
    }

    carrier.post(request(4, "missing", 5.)).unwrap();
    assert!(matches!(
        next(),
        (4, Reply::Drawn(Err(DrawFailure::UnknownSurface(surface)))) if surface == "missing"
    ));
    carrier.post(request(5, "rectangle", -1.)).unwrap();
    assert!(matches!(
        next(),
        (5, Reply::Drawn(Err(DrawFailure::Drawer(why)))) if why.contains("IndexSizeError")
    ));
    let DrawWork::Draw(mut malformed) = request(6, "rectangle", 2.) else {
        unreachable!();
    };
    malformed.args.clear();
    carrier.post(DrawWork::Draw(malformed)).unwrap();
    assert!(matches!(
        next(),
        (6, Reply::Drawn(Err(DrawFailure::Unavailable(why)))) if why.contains("not a list")
    ));
}

#[test]
fn the_abi_recorder_uses_current_color_direction_and_color_space() {
    use exact_engine_api::host_seams::exact_canvas::{ColorSpace, Context2d, DrawError, Frame};
    use exact_engine_api::host_seams::{DataError, DataSource};

    struct Styled;
    impl DataSource for Styled {
        fn query(&mut self, name: &str, _: &[Value]) -> Result<Value, DataError> {
            Err(DataError::UnknownSource(name.into()))
        }
        fn canvas_surfaces(&self) -> Vec<(String, usize)> {
            vec![("styled".into(), 1)]
        }
        fn draw_2d(
            &mut self,
            _: &str,
            _: &[Value],
            ctx: &Context2d,
            _: &Frame,
        ) -> Result<bool, DrawError> {
            assert_eq!(ctx.color_space(), ColorSpace::DisplayP3);
            ctx.set_fill_style_str("currentColor");
            assert_eq!(format!("{:?}", ctx.fill_style()), r##"Color("#00ff00")"##);
            ctx.fill_text("Text", 10., 10.)?;
            Ok(false)
        }
    }

    let (tell, hear) = mpsc::channel();
    let carrier = DrawCarrier::start(|| Styled, move |_, reply| tell.send(reply).unwrap()).unwrap();
    let DrawWork::Draw(mut draw) = request(1, "styled", 2.) else {
        unreachable!();
    };
    draw.environment = DrawEnvironment {
        current_color: Some([0, 255, 0, 255]),
        rtl: true,
        p3: true,
    };
    carrier.post(DrawWork::Draw(draw)).unwrap();
    let reply = hear.recv_timeout(Duration::from_secs(5)).unwrap();
    let Reply::Drawn(Ok(drawing)) = reply else {
        panic!("expected the ABI to record styled text, got {reply:?}");
    };
    let records = list::records(&drawing.lists[0]).unwrap();
    let text = records
        .iter()
        .find(|record| record.op.name() == "FillText")
        .unwrap();
    assert_eq!(text.at(3), 1., "the text run resolves inherited RTL");
}

#[cfg(panic = "unwind")]
#[test]
fn an_unwinding_executor_settles_the_current_and_queued_capabilities() {
    use exact_engine_api::host_seams::exact_canvas::{Context2d, DrawError, Frame};
    use exact_engine_api::host_seams::{DataError, DataSource};

    struct Panics(mpsc::Receiver<()>);
    impl DataSource for Panics {
        fn query(&mut self, name: &str, _: &[Value]) -> Result<Value, DataError> {
            Err(DataError::UnknownSource(name.into()))
        }
        fn canvas_surfaces(&self) -> Vec<(String, usize)> {
            vec![("rectangle".into(), 1)]
        }
        fn draw_2d(
            &mut self,
            _: &str,
            _: &[Value],
            _: &Context2d,
            _: &Frame,
        ) -> Result<bool, DrawError> {
            self.0.recv().unwrap();
            panic!("drawer panicked");
        }
    }

    for during_startup in [false, true] {
        let (release, parked) = mpsc::channel();
        let (tell, hear) = mpsc::channel();
        let carrier = DrawCarrier::start(
            move || {
                if during_startup {
                    parked.recv().unwrap();
                    panic!("drawer startup panicked");
                }
                Panics(parked)
            },
            move |cap, reply| tell.send((cap, reply)).unwrap(),
        )
        .unwrap();
        for key in [1, 2, 3] {
            carrier.post(request(key, "rectangle", 2.)).unwrap();
        }
        release.send(()).unwrap();
        for key in [1, 2, 3] {
            let result = hear.recv_timeout(Duration::from_secs(5));
            assert!(
                matches!(&result, Ok((answer, Reply::Drawn(Err(DrawFailure::Unavailable(why)))))
                    if *answer == key && why.contains("rectangle")),
                "request {key} needs one typed failure, got {result:?}"
            );
        }
        drop(carrier);
        assert!(matches!(
            hear.recv_timeout(Duration::from_secs(5)),
            Err(mpsc::RecvTimeoutError::Disconnected)
        ));
    }
}

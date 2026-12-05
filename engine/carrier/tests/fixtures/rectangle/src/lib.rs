use exact_engine_api::host_seams::exact_canvas::{Context2d, DrawError, Frame};
use exact_engine_api::host_seams::{DataError, DataSource, Value};
use std::thread::{self, ThreadId};

pub struct Rectangle {
    engine_thread: ThreadId,
}

impl Rectangle {
    pub fn new(engine_thread: ThreadId) -> Self {
        Self { engine_thread }
    }
}
impl DataSource for Rectangle {
    fn query(&mut self, source: &str, _: &[Value]) -> Result<Value, DataError> {
        Err(DataError::UnknownSource(source.into()))
    }
    fn canvas_surfaces(&self) -> Vec<(String, usize)> {
        vec![("rectangle".into(), 1)]
    }
    fn draw_2d(
        &mut self,
        _: &str,
        args: &[Value],
        ctx: &Context2d,
        frame: &Frame,
    ) -> Result<bool, DrawError> {
        assert_ne!(thread::current().id(), self.engine_thread);
        assert_eq!(
            frame.pixel_width,
            (frame.width * frame.scale).round() as u32
        );
        assert_eq!(
            frame.pixel_height,
            (frame.height * frame.scale).round() as u32
        );
        let Value::Number(width) = args[0] else {
            panic!("the rectangle takes a number");
        };
        ctx.translate(1., 0.)?;
        ctx.fill_rect(0., 0., width, 5.);
        if width < 0. {
            ctx.arc(0., 0., width, 0., 1.)?;
        }
        Ok(width == 5.)
    }
}

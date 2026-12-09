mod fixture;
mod map;

use exact_canvas::{Context2d, DrawError, Frame};
use exact_data_seam::{DataError, DataSource, Value};

pub struct App;

impl DataSource for App {
    fn query(&mut self, source: &str, args: &[Value]) -> Result<Value, DataError> {
        fixture::App.query(source, args)
    }

    fn canvas_surfaces(&self) -> Vec<(String, usize)> {
        let mut surfaces = fixture::App.canvas_surfaces();
        surfaces.push(("railMap".into(), 0));
        surfaces
    }

    fn draw_2d(
        &mut self,
        surface: &str,
        args: &[Value],
        context: &Context2d,
        frame: &Frame,
    ) -> Result<bool, DrawError> {
        if surface != "railMap" {
            return fixture::App.draw_2d(surface, args, context, frame);
        }
        let stations = ["a", "b", "c", "d", "e", "f", "g", "h", "i"];
        let line = Value::list(
            stations
                .into_iter()
                .map(|id| Value::record(vec![Value::str(id)]))
                .collect(),
        );
        let board = Value::list(vec![Value::record(vec![
            Value::str("next"),
            Value::Number(131.),
            Value::str("Local"),
            Value::str("San Francisco"),
            Value::Number(1_680_000.),
        ])]);
        let inputs = [
            line,
            Value::str("g"),
            board,
            Value::Number(0.),
            Value::Number(16.),
        ];
        map::draw(&inputs, context, frame)
    }
}

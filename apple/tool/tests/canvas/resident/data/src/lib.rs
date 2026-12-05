use exact_engine_api::host_seams::exact_canvas::{Context2d, DrawError, Frame};
use exact_engine_api::host_seams::{DataError, DataSource, Value};

pub struct App;

impl DataSource for App {
    fn query(&mut self, source: &str, args: &[Value]) -> Result<Value, DataError> {
        match (source, args) {
            ("colour", []) => Ok(Value::record(vec![Value::from("#d02020")])),
            _ => Err(DataError::UnknownSource(source.into())),
        }
    }

    fn canvas_surfaces(&self) -> Vec<(String, usize)> {
        vec![
            ("rectangle".into(), 2),
            ("broken".into(), 0),
            ("unsupported".into(), 0),
        ]
    }

    fn draw_2d(
        &mut self,
        surface: &str,
        args: &[Value],
        context: &Context2d,
        frame: &Frame,
    ) -> Result<bool, DrawError> {
        context.clear_rect(0., 0., frame.width, frame.height);
        match surface {
            "rectangle" => {
                let [Value::Number(width), color] = args else {
                    return Err("rectangle expects its width and colour".to_owned().into());
                };
                if *width == 37. {
                    // Let UIKit reach its first presentation attempt while the drawer is still working.
                    std::thread::sleep(std::time::Duration::from_millis(300));
                }
                let color = color
                    .as_str()
                    .ok_or_else(|| DrawError::Message("rectangle expects a colour".into()))?;
                context.set_fill_style_str(color);
                context.fill_rect(frame.width - width, 4., *width, 12.);
                Ok(false)
            }
            "broken" => {
                context.set_fill_style_str("#ff0000");
                context.fill_rect(0., 0., frame.width, frame.height);
                Err("fixture drawer refused".to_owned().into())
            }
            "unsupported" => {
                context.set_fill_style_str("#ff0000");
                context.fill_rect(0., 0., frame.width, frame.height);
                context.save();
                context.begin_path();
                context.rect(0., 0., 10., 10.);
                context.clip();
                Ok(false)
            }
            _ => Err(format!("unknown drawer {surface}").into()),
        }
    }
}

use super::{json, walk_with_capture, Path, PathBuf, Product, Result, Simulator, Value};
use std::{
    fs,
    thread::sleep,
    time::{Duration, Instant},
};

pub(super) fn walk(
    device: &mut Simulator,
    product: &Product,
    steps: &[Value],
    delay: Option<usize>,
    ready: impl Fn(&Value, usize, f64, &Screenshot) -> bool,
) -> Result<Value> {
    assert!(delay.is_none_or(|index| index <= steps.len()));
    let delay_arg = delay.map(|index| index.to_string());
    let arguments = delay_arg
        .as_deref()
        .map(|index| ["--delay-paint-at", index]);
    walk_with_capture(
        device,
        product,
        "/",
        steps,
        "",
        arguments.as_ref().map_or(&[], |args| args.as_slice()),
        |device, name, record, index, checkpoint| {
            let scale = record["scale"].as_f64().unwrap();
            let state = &record["walk"][index];
            let mut held = delay == Some(index);
            let start = Instant::now();
            let deadline = start + Duration::from_secs(10);
            let mut captures = 0;
            loop {
                let path = device.screenshot(name)?;
                captures += 1;
                let shot = Screenshot::open(&path);
                let is_ready = ready(state, index, scale, &shot);
                if held && shot.pixel(shot.width / 2, shot.height / 2) == [255, 0, 255] {
                    assert!(
                        !is_ready,
                        "delayed paint passed the pixel condition at checkpoint {index}"
                    );
                    let mut permit = checkpoint.as_os_str().to_owned();
                    permit.push(".paint-ready");
                    let permit = PathBuf::from(permit);
                    fs::write(&permit, b"").map_err(|error| {
                        format!("write delayed-paint permit {}: {error}", permit.display())
                    })?;
                    eprintln!("delayed paint checkpoint {index} refused the covered screen");
                    held = false;
                } else if !held && is_ready {
                    if captures > 1 {
                        eprintln!(
                            "paint checkpoint {index} settled after {captures} captures ({} ms)",
                            start.elapsed().as_millis()
                        );
                    }
                    return Ok(Some(path));
                }
                if Instant::now() >= deadline {
                    if held {
                        return Err(
                            format!("seed never covered paint at checkpoint {index}").into()
                        );
                    }
                    eprintln!("paint checkpoint {index} did not settle after {captures} captures");
                    return Ok(Some(path)); // The pixel assertions report the last observed colours.
                }
                sleep(Duration::from_millis(75));
            }
        },
    )
}

pub(super) fn rgb(value: &Value) -> [u8; 3] {
    let values = value.as_array().unwrap();
    std::array::from_fn(|index| u8::try_from(values[index].as_u64().unwrap()).unwrap())
}

pub(super) fn near(actual: [u8; 3], expected: [u8; 3]) -> bool {
    actual
        .into_iter()
        .zip(expected)
        .all(|(a, b)| a.abs_diff(b) <= 20)
}

pub(super) fn root_paint_is_ready(
    state: &Value,
    expected: &Value,
    scale: f64,
    shot: &Screenshot,
) -> bool {
    let Some(wanted) = expected.get("paint") else {
        return true;
    };
    let labels = state["labels"].as_array().unwrap();
    expected["texts"].as_array().unwrap().iter().all(|name| {
        labels
            .iter()
            .find(|label| label["text"] == *name && label["shown"] == true)
            .is_some_and(|label| {
                near(
                    shot.label_background(shot.label_bounds(label, scale)),
                    rgb(wanted),
                )
            })
    })
}

pub(super) fn read_presented_pixels(shot: &Path, scale: f64, state: &mut Value) {
    let image = Screenshot::open(shot);
    state["screenshot"] = json!(shot);
    for label in state["labels"].as_array_mut().unwrap() {
        let [x0, y0, x1, y1] = image.label_bounds(label, scale);
        let background = image.label_background([x0, y0, x1, y1]);
        let mut ink = 0;
        if label["shown"] == true && x0 < x1 && y0 < y1 {
            for y in y0..y1 {
                for x in x0..x1 {
                    if image
                        .pixel(x, y)
                        .into_iter()
                        .zip(background)
                        .any(|(a, b)| a.abs_diff(b) > 70)
                    {
                        ink += 1;
                    }
                }
            }
        }
        label["ink"] = json!(ink);
        label["presentedInk"] = json!(ink);
        label["presentedRGB"] = json!(background);
    }
}

pub(super) struct Screenshot {
    pixels: Vec<u8>,
    width: usize,
    height: usize,
    channels: usize,
}

impl Screenshot {
    pub(super) fn open(path: &Path) -> Self {
        let decoder = png::Decoder::new(std::io::BufReader::new(fs::File::open(path).unwrap()));
        let mut reader = decoder.read_info().unwrap();
        let mut pixels = vec![0; reader.output_buffer_size().unwrap()];
        let info = reader.next_frame(&mut pixels).unwrap();
        let channels = match info.color_type {
            png::ColorType::Rgb => 3,
            png::ColorType::Rgba => 4,
            _ => panic!("RGB screenshot"),
        };
        Self {
            pixels,
            width: info.width as usize,
            height: info.height as usize,
            channels,
        }
    }
    fn label_bounds(&self, label: &Value, scale: f64) -> [usize; 4] {
        let raw = label["frame"].as_array().unwrap();
        let [x, y, width, height] = [0, 1, 2, 3].map(|i| raw[i].as_f64().unwrap());
        let low = |value: f64, limit: usize| ((value * scale).max(0.) as usize).min(limit - 1);
        let high = |value: f64, limit: usize| ((value * scale).ceil().max(0.) as usize).min(limit);
        [
            low(x, self.width),
            low(y, self.height),
            high(x + width, self.width),
            high(y + height, self.height),
        ]
    }

    fn label_background(&self, [x0, y0, x1, _]: [usize; 4]) -> [u8; 3] {
        self.pixel(x1.saturating_sub(2).max(x0), (y0 + 2).min(self.height - 1))
    }

    pub(super) fn at_point(&self, [x, y]: [f64; 2], scale: f64) -> [u8; 3] {
        self.pixel((x * scale) as usize, (y * scale) as usize)
    }

    pub(super) fn center(&self) -> [u8; 3] {
        self.pixel(self.width / 2, self.height / 2)
    }

    pub(super) fn pixel(&self, x: usize, y: usize) -> [u8; 3] {
        assert!(x < self.width && y < self.height);
        let i = (y * self.width + x) * self.channels;
        self.pixels[i..i + 3].try_into().unwrap()
    }
}

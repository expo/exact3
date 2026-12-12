//! One held world. Each accepted change is an input at the next tick.
//! A checkpoint lets two alternatives answer for exactly the same moment.
use super::*;
use exact_game_native::{self as native, held, Command, Event, Shown, VIEW};
use serde_json::{json, Value};
use std::io::{BufRead, Write};

// Preserve the short, round-trippable decimal form of each f32 in JSON.
pub(super) fn decimal(x: f32) -> f64 {
    x.to_string().parse().expect("finite shot coordinate")
}

fn vector(v: V) -> [f64; 3] {
    [v.x, v.y, v.z].map(decimal)
}

pub fn settings(shot: Shot) -> Value {
    json!({
        "eye": vector(shot.eye),
        "focus": vector(shot.focus),
        "travel": vector(shot.travel),
        "sun": vector(shot.sun),
        "lens": decimal(shot.lens),
        "exposure": decimal(shot.exposure),
        "sun_lux": decimal(shot.sun_lux),
        "sky_fill": decimal(shot.sky_fill),
        "bounce": decimal(shot.bounce),
        "materials": finish::settings(&shot.materials),
        "balcony_cd": decimal(shot.balcony_cd),
        "smoothing": decimal(shot.smoothing),
        "ripples": decimal(shot.ripples),
        "visitors": shot.visitors,
        "guide": shot.guide,
        "reflections": shot.reflections,
        "slide_x": decimal(shot.slide_x),
        "walker_x": decimal(shot.walker_x),
    })
}

pub(super) fn write_shot(path: &std::path::Path, shot: Shot) -> std::io::Result<()> {
    let tmp = path.with_extension(format!("json.{}.tmp", std::process::id()));
    let mut file = std::fs::File::create_new(&tmp)?;
    let write = || {
        serde_json::to_writer_pretty(&mut file, &settings(shot))?;
        writeln!(file)?;
        drop(file);
        std::fs::rename(&tmp, path)
    };
    let result = write();
    if result.is_err() {
        let _ = std::fs::remove_file(tmp);
    }
    result
}

fn check_rect([w, h]: [u32; 2], [x, y, width, height]: [u32; 4]) -> Result<(), String> {
    if width == 0 || height == 0 || x >= w || y >= h || width > w - x || height > h - y {
        return Err(format!("measure a nonempty rectangle within {w}x{h}"));
    }
    Ok(())
}

// The same display bytes as png. Compare luma at corresponding pixels,
// including any HUD in the rectangle. There is no exposure normalization.
pub(super) fn compare(
    before: &[u8],
    after: &[u8],
    [w, h]: [u32; 2],
    rect: [u32; 4],
) -> Result<Value, String> {
    check_rect([w, h], rect)?;
    let [x, y, width, height] = rect;
    let (mut sum, mut squares, mut delta, mut clipped) = (0., 0., 0., 0u64);
    let (mut rgb, mut changed) = (0., 0u64);
    for row in y..y + height {
        for col in x..x + width {
            let i = 4 * (row as usize * w as usize + col as usize);
            let luma = |rgb: &[u8]| {
                0.2126 * f64::from(rgb[i])
                    + 0.7152 * f64::from(rgb[i + 1])
                    + 0.0722 * f64::from(rgb[i + 2])
            };
            let a = luma(after);
            sum += a;
            squares += a * a;
            delta += (a - luma(before)).powi(2);
            for c in i..i + 3 {
                rgb += (f64::from(after[c]) - f64::from(before[c])).powi(2);
            }
            changed += u64::from(after[i..i + 3] != before[i..i + 3]);
            clipped += u64::from(after[i..i + 3].contains(&255));
        }
    }
    let n = f64::from(width) * f64::from(height);
    let mean = sum / n;
    Ok(json!({
        "rect":rect, "luma_mean":mean,
        "luma_stddev":(squares/n-mean*mean).max(0.).sqrt(),
        "rms_delta":(delta/n).sqrt(),
        "rgb_rms_delta":(rgb/(3.*n)).sqrt(),"changed_pixels":changed,
        "clipped_fraction":clipped as f64/n,
    }))
}

pub(super) struct Editor {
    world: native::World,
    frame: held::Drawn,
    mark: Vec<u8>,
    mark_tick: u64,
    reference: Vec<u8>,
}

impl Editor {
    pub(super) fn open(
        options: &native::Options<Baths>,
        mut command: Command,
    ) -> Result<Self, String> {
        // Request a readable display. A file is only written by the png command.
        command.screenshot = Some(Default::default());
        let (mut world, mut frame) = held::run(options, &command)?;
        frame.sound = None;
        let mark = world.session.save()?;
        let mark_tick = world.sim().tick().0;
        let reference = frame.picture.clone().ok_or("missing initial picture")?;
        Ok(Self {
            world,
            frame,
            mark,
            mark_tick,
            reference,
        })
    }

    fn status(&self) -> Value {
        let read = self.world.sim().world();
        let shot = *read.resource::<Shot>();
        let trip = *read.resource::<Trip>();
        let (eye, _, _) = trip.camera(shot, read.tick().0);
        json!({
            "tick":read.tick().0,"hash":format!("{:016x}",self.frame.hash),
            "phase":trip.phase(),"can_ride":trip.can_ride(shot.slide_x),
            "eye":vector(eye),"settings":settings(shot),
        })
    }

    fn refresh(&mut self) -> Result<Value, String> {
        let Shown::Done(Some(bytes)) = self.world.draw(1., true, &mut |_| {})? else {
            return Err("no frame. Restart the held preview".into());
        };
        self.frame.picture = Some(bytes);
        self.frame.report = self.world.session.report(VIEW, 1.)?;
        self.frame.hash = self.world.session.hash()?;
        Ok(self.status())
    }

    fn apply(&mut self, shot: Shot) -> Result<(), String> {
        self.world
            .apply(Event::Message(live::TOPIC.into(), data::encode(&shot)))?;
        self.world.session.advance(1)?;
        Ok(())
    }

    fn view(&self, name: &Value) -> Result<Shot, String> {
        let read = self.world.sim().world();
        if read.resource::<Trip>().mode != trip::Mode::Gallery {
            return Err("a reference view needs the gallery camera".into());
        }
        let views = finish::views(&read.resource::<Shot>());
        let changes = name
            .as_str()
            .and_then(|key| views[key].as_object())
            .ok_or("unknown reference view, see library")?;
        patch(settings(*read.resource::<Shot>()), changes.clone())
    }

    fn sample(&mut self, shot: Shot) -> Result<Vec<u8>, String> {
        self.apply(shot)?;
        let Shown::Done(Some(bytes)) = self.world.draw(1., true, &mut |_| {})? else {
            return Err("no frame for comparison".into());
        };
        Ok(bytes)
    }

    fn compare_finishes(&mut self, value: &Value) -> Result<Value, String> {
        let req = value.as_object().ok_or("compare needs materials")?;
        for key in req.keys() {
            if !matches!(key.as_str(), "materials" | "view" | "rect" | "png") {
                return Err(format!("unknown compare option {key}"));
            }
        }
        let before = match req.get("view") {
            Some(name) => self.view(name)?,
            None => *self.world.sim().world().resource::<Shot>(),
        };
        let mut after = before;
        finish::patch(
            &mut after.materials,
            req.get("materials").ok_or("compare needs materials")?,
        )?;
        let [w, h] = self.frame.report.pixels;
        let rect = match req.get("rect") {
            Some(r) => {
                serde_json::from_value(r.clone()).map_err(|_| "rect expects [x,y,width,height]")?
            }
            None => [0, 0, w, h],
        };
        check_rect([w, h], rect)?;
        let output = req
            .get("png")
            .map(|v| {
                v.as_str()
                    .filter(|s| s.ends_with(".png"))
                    .ok_or("png expects a .png path")
            })
            .transpose()?;
        // Keep both the user's mark and the displayed image. Even a draw
        // failure returns to the original world before reporting the error.
        let checkpoint = self.world.session.save()?;
        let result = (|| -> Result<_, String> {
            let a = self.sample(before)?;
            let tick = self.world.sim().tick().0;
            self.world.session.load(&checkpoint)?;
            let b = self.sample(after)?;
            Ok((a, b, tick))
        })();
        self.world.session.load(&checkpoint)?;
        let (a, b, tick) = result?;
        let mut report = compare(&a, &b, [w, h], rect)?;
        report["tick"] = tick.into();
        report["baseline"] = compare(&a, &a, [w, h], rect)?;
        report["view"] = value["view"].clone();
        report["materials"] = finish::settings(&after.materials);
        if let Some(file) = output {
            let mut pair = Vec::with_capacity(a.len() + b.len());
            let row = w as usize * 4;
            for (left, right) in a.chunks_exact(row).zip(b.chunks_exact(row)) {
                pair.extend_from_slice(left);
                pair.extend_from_slice(right);
            }
            std::fs::write(file, held::png(&pair, [2 * w, h], false))
                .map_err(|e| format!("{file}: {e}"))?;
            report["png"] = file.into();
        }
        Ok(report)
    }

    fn request(&mut self, line: &str) -> Result<Option<Value>, String> {
        let mut req: serde_json::Map<String, Value> =
            serde_json::from_str(line).map_err(|e| e.to_string())?;
        if req.contains_key("pick") {
            let target = req.remove("target").unwrap_or(json!("slide"));
            let target = target.as_str().ok_or("target must be a name")?;
            let point = serde_json::from_value(req.remove("pick").unwrap())
                .map_err(|_| "pick expects [x,y]")?;
            if !req.is_empty() {
                return Err("pick accepts only target".into());
            }
            return pick::inspect(&self.world, &self.frame, point, target).map(Some);
        }
        if req.len() != 1 {
            return Err("send one command per line".into());
        }
        let (verb, value) = req.into_iter().next().unwrap();
        match verb.as_str() {
            "library" if value == true => {
                return Ok(Some(finish::library(
                    *self.world.sim().world().resource::<Shot>(),
                )))
            }
            "view" => self.apply(self.view(&value)?)?,
            "compare" => return self.compare_finishes(&value).map(Some),
            "set" => {
                let changes = value
                    .as_object()
                    .filter(|obj| !obj.is_empty())
                    .ok_or("set needs shot fields")?;
                let next = {
                    let read = self.world.sim().world();
                    let shot = *read.resource::<Shot>();
                    let next = patch(settings(shot), changes.clone())?;
                    live::check(shot, *read.resource::<Trip>(), next)?;
                    next
                };
                self.apply(next)?;
            }
            "step" => {
                let ticks = value
                    .as_u64()
                    .filter(|t| (1..=3600).contains(t))
                    .ok_or("step expects 1 to 3600 ticks")?;
                self.world.session.advance(ticks)?;
            }
            "mark" if value == true => {
                self.mark = self.world.session.save()?;
                self.mark_tick = self.world.sim().tick().0;
                self.reference
                    .clone_from(self.frame.picture.as_ref().ok_or("no picture")?);
                return Ok(Some(self.status()));
            }
            "restore" if value == true => self.world.session.load(&self.mark)?,
            "measure" => {
                let rect = serde_json::from_value(value)
                    .map_err(|_| "measure expects [x,y,width,height]")?;
                let picture = self.frame.picture.as_deref().ok_or("no picture")?;
                let mut report = compare(&self.reference, picture, self.frame.report.pixels, rect)?;
                report["mark_tick"] = self.mark_tick.into();
                report["tick"] = self.world.sim().tick().0.into();
                return Ok(Some(report));
            }
            "write" => {
                let file = value
                    .as_str()
                    .filter(|p| p.ends_with(".json"))
                    .ok_or("write expects a .json path")?;
                let shot = *self.world.sim().world().resource::<Shot>();
                write_shot(file.as_ref(), shot).map_err(|e| format!("{file}: {e}"))?;
                return Ok(Some(json!({"write":file,"tick":self.world.sim().tick().0})));
            }
            "png" => {
                let file = value
                    .as_str()
                    .filter(|p| p.ends_with(".png"))
                    .ok_or("png expects a .png path")?;
                let rgba = self.frame.picture.as_deref().ok_or("no picture")?;
                std::fs::write(file, held::png(rgba, self.frame.report.pixels, false))
                    .map_err(|e| format!("{file}: {e}"))?;
                return Ok(Some(json!({"png":file,"tick":self.world.sim().tick().0})));
            }
            _ => return Err(
                "use library, view, compare, set, step, mark, restore, measure, pick, png or write"
                    .into(),
            ),
        }
        Ok(None)
    }

    pub(super) fn reply(&mut self, line: &str) -> Result<Value, String> {
        match self.request(line) {
            Ok(Some(reply)) => Ok(reply),
            Ok(None) => self.refresh(),
            Err(e) => {
                let mut state = self.status();
                state["error"] = e.into();
                Ok(state)
            }
        }
    }
}

pub fn run(
    options: &native::Options<Baths>,
    args: impl Iterator<Item = String>,
) -> Result<(), String> {
    let command = Command::parse(std::iter::once("--held".to_owned()).chain(args))?;
    if command.window
        || command.offscreen
        || command.seconds.is_some()
        || command.hash
        || command.frames.is_some()
        || command.save.is_some()
        || command.screenshot.is_some()
        || command.report.is_some()
    {
        return Err("use --edit with --ticks, --input, --load, --size or --scale".into());
    }
    let mut editor = Editor::open(options, command)?;
    let mut out = std::io::stdout().lock();
    writeln!(out, "{}", editor.status()).map_err(|e| e.to_string())?;
    for line in std::io::stdin().lock().lines() {
        let reply = editor.reply(&line.map_err(|e| e.to_string())?)?;
        writeln!(out, "{reply}").map_err(|e| e.to_string())?;
    }
    Ok(())
}
